mod arrange;
mod branches;
mod combine;
mod commit;
mod discarded;
mod log;
mod look;
mod losses;
mod network;
mod originals;
mod patch;
mod place;
mod remotes;
mod stash;
mod stopped;
mod undo;

use std::collections::BTreeMap;
use std::env;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::thread;

use text_editor_protocol::{
    Answer, Call, Event, FileId, GitStep, Problem, Project, Reply, Standing,
};

use crate::compare::Comparer;
use crate::files::decode;
use crate::later::Later;
use crate::trusted::{Trusted, repository};
pub use arrange::Stores;
pub use discarded::Discarded;
use look::Look;
use network::Network;

/// The maximum size in bytes of a staged version that is compared.
const LONGEST: usize = 16 * 1024 * 1024;

/// The environment variables in which Git passes the repository and the author of a commit to its
/// editor.
const OF_ONE_COMMIT: [&str; 5] =
    ["GIT_DIR", "GIT_WORK_TREE", "GIT_AUTHOR_NAME", "GIT_AUTHOR_EMAIL", "GIT_AUTHOR_DATE"];

/// A Git command that changes the repository of a file.
#[derive(Debug)]
pub enum Action {
    Stage,
    Commit { message: String },
}

#[derive(Debug)]
enum Job {
    Act(u64, PathBuf, Action),
    Look(FileId, PathBuf),
    Forget(FileId),
    Standings(PathBuf, Later),
    View(Call, Later),
}

/// Runs Git commands one after the other on a separate thread, because a hook can take a long time.
#[derive(Debug)]
pub struct Git {
    jobs: Sender<Job>,
    network: Network,
    trusted: Trusted,
}

impl Git {
    pub fn new(
        reply: impl Fn(Reply) + Send + 'static,
        tell: impl Fn(Event) + Send + 'static,
        comparer: Comparer,
        trusted: Trusted,
        stores: Stores,
        host: &Path,
    ) -> Self {
        let (jobs, waiting) = channel();
        let (network, own_trusted) = (Network::new(host), trusted.clone());
        let watch = Watch {
            tell,
            comparer,
            trusted,
            stores,
            open: BTreeMap::new(),
            looks: BTreeMap::new(),
            staged: BTreeMap::new(),
        };
        thread::spawn(move || watch.work(&waiting, &reply));
        Self { jobs, network, trusted: own_trusted }
    }

    /// Queues an action. The reply to the request `id` follows when the action ends.
    pub fn start(&self, id: u64, path: PathBuf, action: Action) {
        let _ = self.jobs.send(Job::Act(id, path, action));
    }

    /// Requests the branch and the staged version of a file. The other jobs in the queue run first.
    pub fn look(&self, file: FileId, path: PathBuf) {
        let _ = self.jobs.send(Job::Look(file, path));
    }

    pub fn forget(&self, file: FileId) {
        let _ = self.jobs.send(Job::Forget(file));
    }

    /// Queues a request for the branch and the `git status` of a folder.
    pub fn standings(&self, folder: PathBuf, later: Later) {
        let _ = self.jobs.send(Job::Standings(folder, later));
    }

    /// Stops a step that talks to a server.
    pub fn stop(&self, call: u64) {
        self.network.stop(call);
    }

    /// Queues a call of the Git view. A step that talks to a server runs beside the other jobs, because
    /// it can take a long time.
    pub fn view(&self, call: Call, later: Later) {
        match call {
            Call::Git { folder, step } if step.needs_server() => {
                let trusted = self.trusted.clone();
                self.network.start(later, move |line| {
                    let look = trusted_look(&trusted, &folder)?;
                    match &step {
                        GitStep::Push(push) => network::push(line, &look, push),
                        GitStep::Fetch { remote } => {
                            network::fetch(line, &look, remote.as_deref(), None)
                        }
                        GitStep::FetchBranch(own) => network::fetch(line, &look, None, Some(own)),
                        _ => Err(Problem::BadChange),
                    }
                });
            }
            call => _ = self.jobs.send(Job::View(call, later)),
        }
    }
}

struct Watch<Tell> {
    tell: Tell,
    comparer: Comparer,
    trusted: Trusted,
    stores: Stores,
    /// The open files whose Git state was requested.
    open: BTreeMap<FileId, PathBuf>,
    /// The files whose branch and staged version must be read again.
    looks: BTreeMap<FileId, PathBuf>,
    /// The blob ID of the staged version that the comparer has for each file.
    staged: BTreeMap<FileId, String>,
}

impl<Tell: Fn(Event)> Watch<Tell> {
    fn work(mut self, waiting: &Receiver<Job>, reply: &impl Fn(Reply)) {
        loop {
            let job = if self.looks.is_empty() {
                waiting.recv().map_err(|_| TryRecvError::Disconnected)
            } else {
                waiting.try_recv()
            };
            match job {
                Ok(Job::Act(id, path, action)) => {
                    reply(Reply { id, result: run(&path, action, &self.trusted) });
                    // A commit also changes the state of the other files in the repository.
                    self.looks.clone_from(&self.open);
                }
                Ok(Job::Look(file, path)) => {
                    self.open.insert(file, path.clone());
                    self.looks.insert(file, path);
                }
                Ok(Job::Forget(file)) => {
                    self.open.remove(&file);
                    self.looks.remove(&file);
                    self.staged.remove(&file);
                }
                Ok(Job::Standings(folder, later)) => {
                    let standings = standings(&folder);
                    let branch = standings.is_ok().then(|| branch(&folder)).flatten();
                    let standings = standings.unwrap_or_default();
                    later.answer(Ok(Answer::Standings { branch, standings }));
                }
                Ok(Job::View(call, later)) => {
                    later.answer(self.view(&call));
                    if !matches!(call, Call::Repository { .. } | Call::Draft { .. }) {
                        self.looks.clone_from(&self.open);
                    }
                }
                Err(TryRecvError::Empty) => self.look_into_a_folder(),
                Err(TryRecvError::Disconnected) => return,
            }
        }
    }

    /// Runs a call of the Git view. All of them except a look need the trust of the user, because the
    /// repository can define hooks and filters.
    fn view(&self, call: &Call) -> Result<Answer, Problem> {
        let look = |folder: &str| trusted_look(&self.trusted, folder);
        match call {
            Call::Repository { folder, open } => {
                let repository = Look::new(Path::new(folder))?.repository(open);
                repository.map(|own| Answer::Repository(Box::new(own))).map_err(Problem::System)
            }
            Call::Arrange { folder, act, parts } => {
                let id = arrange::arrange(&look(folder)?, *act, parts, &self.stores)?;
                Ok(id.map_or(Answer::Done, |id| Answer::Discarded { id }))
            }
            Call::Git { folder, step } => match step {
                GitStep::LastDiscard => {
                    let look = Look::new(Path::new(folder))?;
                    undo::last(&look, &self.stores).map(Answer::LastDiscard)
                }
                GitStep::UndoDiscard { id } => {
                    let paths = undo::bring_back(&look(folder)?, id, &self.stores)?;
                    Ok(Answer::Restored { paths })
                }
                GitStep::Remotes => {
                    let look = Look::new(Path::new(folder))?;
                    remotes::remotes(&look)
                        .map(|own| Answer::Remotes(Box::new(own)))
                        .map_err(Problem::System)
                }
                GitStep::Combine(own) => {
                    combine::combine(&look(folder)?, own).map(Answer::Combined)
                }
                GitStep::Push(_) | GitStep::Fetch { .. } | GitStep::FetchBranch(_) => {
                    Err(Problem::BadChange)
                }
                GitStep::Branches => {
                    let branches = branches::list(&Look::new(Path::new(folder))?);
                    branches.map(|own| Answer::Branches(Box::new(own))).map_err(Problem::System)
                }
                GitStep::Log { count } => {
                    let log = log::log(&Look::new(Path::new(folder))?, *count);
                    log.map(|own| Answer::Log(Box::new(own))).map_err(Problem::System)
                }
                GitStep::Show { id } => {
                    let commit = log::show(&Look::new(Path::new(folder))?, id)?;
                    Ok(Answer::Commit(Box::new(commit)))
                }
                GitStep::ShowStash { id } => {
                    let commit = log::show_stash(&Look::new(Path::new(folder))?, id)?;
                    Ok(Answer::Commit(Box::new(commit)))
                }
                GitStep::Stash(step) => stash::change(&look(folder)?, step).map(Answer::Stashed),
                GitStep::Resume { stopped, act } => {
                    let done = stopped::resume(&look(folder)?, stopped, *act, &self.stores);
                    done.map(|(done, kept)| Answer::Resumed { done, kept })
                }
                GitStep::Switch(_)
                | GitStep::CreateBranch { .. }
                | GitStep::RenameBranch { .. }
                | GitStep::DeleteBranch { .. }
                | GitStep::RestoreBranch(_) => {
                    branches::change(&look(folder)?, step).map(Answer::Branched)
                }
            },
            Call::Draft { folder, content } => {
                commit::draft(&Look::new(Path::new(folder))?, *content).map(Answer::Draft)
            }
            Call::CommitDraft { folder, content, id, message } => {
                let summary = commit::commit(&look(folder)?, *content, *id, message)?;
                Ok(Answer::Committed { summary })
            }
            _ => Err(Problem::BadChange),
        }
    }

    /// Updates the waiting files of one folder together, because each Git process takes time to
    /// start.
    fn look_into_a_folder(&mut self) {
        let Some(folder) = self.looks.values().next().map(|path| folder(path).to_owned()) else {
            return;
        };
        let (files, others) = std::mem::take(&mut self.looks)
            .into_iter()
            .partition(|(_, path)| self::folder(path) == folder);
        self.looks = others;
        let files: BTreeMap<_, _> = files;
        let staged = staged(&folder, files.values());
        let branch = staged.is_ok().then(|| branch(&folder)).flatten();
        let staged = staged.unwrap_or_default();
        for (file, path) in files {
            (self.tell)(Event::Branch { file, branch: branch.clone() });
            let staged = path.file_name().and_then(|name| staged.get(&*name.to_string_lossy()));
            if staged == self.staged.get(&file) {
                continue;
            }
            self.comparer.stage(file, staged.and_then(|number| content(&folder, number)));
            match staged {
                Some(number) => self.staged.insert(file, number.clone()),
                None => self.staged.remove(&file),
            };
        }
    }
}

/// Prepares a step that can run the hooks and filters of a repository.
fn trusted_look(trusted: &Trusted, folder: &str) -> Result<Look, Problem> {
    let look = Look::new(Path::new(folder))?;
    if trusted.covers(&look.project) {
        return Ok(look);
    }
    Err(Problem::NotTrusted { project: look.project, program: "Git".into() })
}

fn folder(path: &Path) -> &Path {
    path.parent().unwrap_or(path)
}

/// Returns the blob IDs of the staged versions of some files in a folder, by file name. A file with
/// a merge conflict is left out.
fn staged<'a>(
    folder: &Path,
    files: impl Iterator<Item = &'a PathBuf> + Clone,
) -> Result<BTreeMap<String, String>, String> {
    let names = files.filter_map(|path| path.file_name());
    let list = git(folder, |git| {
        only_look(git)
            .args(["--literal-pathspecs", "ls-files", "--stage", "-z", "--"])
            .args(names.clone())
    })?;
    let entry = |line: &str| {
        let (numbers, name) = line.split_once('\t')?;
        let mut numbers = numbers.split(' ').skip(1);
        let number = numbers.next()?;
        (numbers.next()? == "0").then(|| (name.to_owned(), number.to_owned()))
    };
    Ok(list.split('\0').filter_map(entry).collect())
}

/// Returns a staged version, with its line endings converted as in an open file.
fn content(folder: &Path, number: &str) -> Option<String> {
    let text = output(folder, |git| only_look(git).args(["cat-file", "blob", number])).ok()?;
    let (text, _) = decode(Some(text).filter(|text| text.len() <= LONGEST)?).ok()?;
    Some(text)
}

/// Runs `git status` in a folder. The command does not write to the index, and it does not start a
/// hook or a filter of the repository. Only the commit of a submodule is compared, because its
/// files can have filters of their own.
fn standings(folder: &Path) -> Result<Vec<Standing>, String> {
    let prefix = git(folder, |git| git.args(["rev-parse", "--show-prefix"]))?;
    let prefix = prefix.trim_end_matches(['\r', '\n']);
    let filters = own_filters(folder)?;
    let list = git(folder, |git| {
        only_look(git).envs(filters.iter().map(|(name, value)| (name, value)));
        git.args(["--no-optional-locks", "status", "--porcelain=v1", "-z", "--no-renames"]);
        git.args(["--untracked-files=normal", "--ignored=traditional"]);
        git.args(["--ignore-submodules=dirty", "--", "."])
    })?;
    let standing = |entry: &str| {
        let mut signs = entry.chars();
        let signs = [signs.next()?, signs.next()?];
        let path = entry.get(3..)?;
        // If this folder or one of its parents is untracked or ignored, Git reports only that one.
        // The path is then empty, which stands for this folder.
        let path = path.strip_prefix(prefix).unwrap_or_default().trim_end_matches('/');
        Some(Standing { path: path.to_owned(), signs })
    };
    Ok(list.split('\0').filter_map(standing).collect())
}

/// Returns the current branch, or the short commit hash if `HEAD` is detached.
fn branch(folder: &Path) -> Option<String> {
    let name =
        git(folder, |git| only_look(git).args(["symbolic-ref", "--quiet", "--short", "HEAD"]));
    let name =
        name.or_else(|_| git(folder, |git| only_look(git).args(["rev-parse", "--short", "HEAD"])));
    name.ok().map(|name| name.trim().to_owned())
}

/// Returns the project of the repository around a folder.
///
/// The settings of a repository can name any folder as its working tree. Its hooks and filters would then
/// run with the trust in that folder. So this fails if Git finds another repository, or none, from there.
fn project(folder: &Path) -> Result<Project, Problem> {
    let ask = |folder: &Path, what: &str| {
        let line = git(folder, |git| git.args(["rev-parse", what])).map_err(Problem::System)?;
        // The name of a folder can also end in a line break.
        Ok(line.strip_suffix('\n').map(str::to_owned).unwrap_or(line))
    };
    let project = repository(Path::new(&ask(folder, "--show-toplevel")?));
    let project = project.map_err(crate::files::system)?;
    let top = Path::new(&project.folder);
    if dunce::canonicalize(folder).is_ok_and(|folder| folder == top) {
        return Ok(project);
    }
    let own = ask(folder, "--absolute-git-dir")?;
    if ask(top, "--absolute-git-dir").is_ok_and(|other| other == own) {
        return Ok(project);
    }
    refuse(format!("The repository {own} is for the files of another folder, {}", project.folder))
}

/// Runs an action in a repository that the user has trusted, because the repository can define
/// hooks and filters.
fn run(path: &Path, action: Action, trusted: &Trusted) -> Result<Answer, Problem> {
    let folder = folder(path);
    let git =
        |fill: &dyn Fn(&mut Command) -> &mut Command| git(folder, fill).map_err(Problem::System);
    let project = project(folder)?;
    if !trusted.covers(&project) {
        return Err(Problem::NotTrusted { project, program: "Git".into() });
    }
    match action {
        Action::Stage => {
            git(&|git| git.args(["--literal-pathspecs", "add", "--"]).arg(path))?;
            Ok(Answer::Done)
        }
        Action::Commit { message } => {
            git(&|git| git.args(["commit", "--quiet", "-m", &message]))?;
            let summary = git(&|git| git.args(["log", "-1", "--format=%h %s"]))?;
            Ok(Answer::Committed { summary: summary.trim().to_owned() })
        }
    }
}

/// Configures a command that the user did not request, so that it does not start a program from the
/// configuration of the repository.
fn only_look(git: &mut Command) -> &mut Command {
    // In a partial clone, Git would download a missing blob from the server.
    git.args(["-c", "core.fsmonitor=false"]).env("GIT_NO_LAZY_FETCH", "1")
}

/// Returns the environment variables that replace each filter from the configuration of the
/// repository with the one of the user, or with none.
fn own_filters(folder: &Path) -> Result<Vec<(String, String)>, String> {
    let list = output(folder, |git| {
        // Without any match, the command fails. The first option prevents that.
        git.args(["-c", "filter.none.required=false", "config", "--show-scope", "-z"]);
        git.args(["--get-regexp", r"^filter\."])
    })?;
    // With a replacement character in its name, the filter would stay active.
    let list = String::from_utf8(list).map_err(|_| "A filter has an invalid name".to_owned())?;
    let mut parts = list.split('\0');
    let mut settings = BTreeMap::<_, (bool, Option<&str>)>::new();
    while let (Some(scope), Some(setting)) = (parts.next(), parts.next()) {
        let (name, value) = setting.split_once('\n').unwrap_or((setting, "true"));
        let setting = settings.entry(name).or_default();
        if matches!(scope, "system" | "global" | "command") {
            setting.1 = Some(value);
        } else {
            setting.0 = true;
        }
    }
    // The user can have set some variables of this kind, which stay valid.
    let first = env::var("GIT_CONFIG_COUNT").ok().and_then(|count| count.parse().ok());
    let mut count: usize = first.unwrap_or_default();
    let mut variables = Vec::new();
    for (name, (_, own)) in
        settings.into_iter().filter(|(_, (is_of_repository, _))| *is_of_repository)
    {
        let none = if name.ends_with(".required") { "false" } else { "" };
        variables.push((format!("GIT_CONFIG_KEY_{count}"), name.to_owned()));
        variables.push((format!("GIT_CONFIG_VALUE_{count}"), own.unwrap_or(none).to_owned()));
        count += 1;
    }
    variables.push(("GIT_CONFIG_COUNT".to_owned(), count.to_string()));
    Ok(variables)
}

fn git(folder: &Path, fill: impl Fn(&mut Command) -> &mut Command) -> Result<String, String> {
    output(folder, fill).map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
}

/// Runs Git and returns its output, or the first line of its error message.
fn output(folder: &Path, fill: impl Fn(&mut Command) -> &mut Command) -> Result<Vec<u8>, String> {
    let output = fill(&mut command(folder)).output();
    let output = output.map_err(|error| format!("Could not start Git: {error}"))?;
    if output.status.success() { Ok(output.stdout) } else { Err(first_line(&output)) }
}

/// Runs a Git command that reads an input, and returns its output, or the first line of its error
/// message.
fn run_with_input(git: &mut Command, input: Vec<u8>) -> Result<Vec<u8>, String> {
    let output = run_with_output(git, input)?;
    if output.status.success() { Ok(output.stdout) } else { Err(first_line(&output)) }
}

/// Runs a Git command that reads an input, and returns its output also if it has failed.
fn run_with_output(git: &mut Command, input: Vec<u8>) -> Result<Output, String> {
    let git = git.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let start = |error| format!("Could not start Git: {error}");
    let mut git = git.spawn().map_err(start)?;
    // A hook can write more than Git takes at once, before Git reads the input.
    let writing = git.stdin.take().map(|mut stdin| {
        thread::spawn(move || {
            let _ = stdin.write_all(&input);
        })
    });
    let output = git.wait_with_output().map_err(start)?;
    let _ = writing.map(thread::JoinHandle::join);
    Ok(output)
}

/// Returns the error of a step that can run hooks, with all that the step has written. The message starts
/// with `what`, such as `Not merged`.
fn not_done(what: &str, output: &Output) -> Problem {
    let text = [&output.stdout[..], &output.stderr[..]].concat();
    let output = String::from_utf8_lossy(&text).trim().to_owned();
    Problem::GitFailed { reason: reason(what, &output), output, is_clear: false }
}

/// The message of Git about a hook that refuses a rebase. It starts with `fatal: ` before Git 2.47.
const HOOK_REFUSED: &str = "error: The pre-rebase hook refused to rebase.";

/// Returns the line of an output that probably says why a step has failed. Only Git starts a line with
/// `fatal: `. Any other line can be from a hook, and does not say by itself what has happened.
fn reason(what: &str, output: &str) -> String {
    let mut lines = output.lines().map(str::trim).filter(|line| !line.is_empty());
    let from_git = |line: &str| line.starts_with("fatal: ") || line == HOOK_REFUSED;
    let own = lines.clone().find(|line| from_git(line));
    if let Some((_, reason)) = own.and_then(|line| line.split_once(": ")) {
        return format!("{what}: {reason}");
    }
    let first = lines.next().map(|line| line.strip_prefix("error: ").unwrap_or(line));
    let cause = first.map_or_else(
        || " without a message".into(),
        |line| format!(": {}", line.trim_end_matches(':')),
    );
    format!("{what}. A hook or Git stopped it{cause}")
}

/// Runs a command with the hooks and filters of the repository, but without an editor. An error message
/// starts with `what`.
fn act(look: &Look, what: &str, arguments: &[&str]) -> Result<(), Problem> {
    let mut git = command(&look.top);
    git.args(arguments).envs([("GIT_EDITOR", ":"), ("GIT_SEQUENCE_EDITOR", ":")]);
    let output = git.output();
    let output =
        output.map_err(|error| Problem::System(format!("Could not start Git: {error}")))?;
    if output.status.success() { Ok(()) } else { Err(not_done(what, &output)) }
}

fn refuse<T>(reason: impl Into<String>) -> Result<T, Problem> {
    Err(Problem::System(reason.into()))
}

fn list_of(names: impl IntoIterator<Item = impl AsRef<str>>) -> String {
    list(&names.into_iter().map(|name| name.as_ref().to_owned()).collect::<Vec<_>>())
}

/// Returns up to three names in words.
fn list(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [one, other] => format!("{one} and {other}"),
        [one, two, three] => format!("{one}, {two} and {three}"),
        [one, two, rest @ ..] => format!("{one}, {two} and {} other files", rest.len()),
    }
}

/// Creates a Git command in a folder. It runs without input and never waits for an answer.
fn command(folder: &Path) -> Command {
    let mut command = Command::new("git");
    prepared(&mut command, folder);
    command
}

/// Adds what each Git command needs.
fn prepared<'a>(command: &'a mut Command, folder: &Path) -> &'a mut Command {
    command.arg("-C").arg(folder).stdin(Stdio::null());
    // The editor cannot show a password prompt of Git, so the command fails instead.
    command.env("GIT_TERMINAL_PROMPT", "0");
    // Git sets this variable for the editor of a commit message, and it is valid only in that
    // repository.
    command.env_remove("GIT_INDEX_FILE");
    // Git sets `GIT_EXEC_PATH` for the programs that it starts. Without it, the other variables are
    // settings of the user, so Git must receive them.
    if env::var_os("GIT_EXEC_PATH").is_some() {
        for name in OF_ONE_COMMIT {
            command.env_remove(name);
        }
    }
    crate::server::quiet(command)
}

/// Returns the first line of the error message of Git.
fn first_line(output: &Output) -> String {
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    let all = text(&output.stderr) + "\n" + &text(&output.stdout);
    let first = all.lines().find(|line| !line.trim().is_empty() && !line.starts_with("On branch"));
    first.unwrap_or("Git failed without an error message").to_owned()
}
