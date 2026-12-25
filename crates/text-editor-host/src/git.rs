use std::collections::BTreeMap;
use std::env;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::thread;

use text_editor_protocol::{Answer, Event, FileId, Problem, Reply, Standing};

use crate::compare::Comparer;
use crate::files::decode;
use crate::later::Later;

/// The most bytes of a staged text that is compared.
const LONGEST: usize = 16 * 1024 * 1024;

/// What Git tells its editor about the repository and the author of a commit.
const OF_ONE_COMMIT: [&str; 5] =
    ["GIT_DIR", "GIT_WORK_TREE", "GIT_AUTHOR_NAME", "GIT_AUTHOR_EMAIL", "GIT_AUTHOR_DATE"];

/// What Git does with a file and its repository.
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
}

/// Runs Git on a thread of its own, one command after the other. A hook can take long.
#[derive(Debug)]
pub struct Git {
    jobs: Sender<Job>,
}

impl Git {
    pub fn new(
        reply: impl Fn(Reply) + Send + 'static,
        tell: impl Fn(Event) + Send + 'static,
        comparer: Comparer,
    ) -> Self {
        let (jobs, waiting) = channel();
        let watch = Watch {
            tell,
            comparer,
            open: BTreeMap::new(),
            looks: BTreeMap::new(),
            staged: BTreeMap::new(),
        };
        thread::spawn(move || watch.work(&waiting, &reply));
        Self { jobs }
    }

    /// Answers the call with this number later.
    pub fn start(&self, id: u64, path: PathBuf, action: Action) {
        let _ = self.jobs.send(Job::Act(id, path, action));
    }

    /// Tells the state of the repository of a file, once the other work is done.
    pub fn look(&self, file: FileId, path: PathBuf) {
        let _ = self.jobs.send(Job::Look(file, path));
    }

    pub fn forget(&self, file: FileId) {
        let _ = self.jobs.send(Job::Forget(file));
    }

    /// Tells how Git sees all that is in a folder, once the other work is done.
    pub fn standings(&self, folder: PathBuf, later: Later) {
        let _ = self.jobs.send(Job::Standings(folder, later));
    }
}

struct Watch<Tell> {
    tell: Tell,
    comparer: Comparer,
    /// Every file that it has looked at and that is still open.
    open: BTreeMap<FileId, PathBuf>,
    /// The files to look at.
    looks: BTreeMap<FileId, PathBuf>,
    /// The number of the staged text of each file, as the comparer knows it.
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
                    reply(Reply { id, result: run(&path, action).map_err(Problem::System) });
                    // A commit is news for the other files of the repository too.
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
                Err(TryRecvError::Empty) => self.look_into_a_folder(),
                Err(TryRecvError::Disconnected) => return,
            }
        }
    }

    /// Looks at the files of one folder together, since each start of Git takes a while.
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

fn folder(path: &Path) -> &Path {
    path.parent().unwrap_or(path)
}

/// The numbers of the staged texts of some files in a folder, by their names. A file in a conflict
/// has none.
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

/// A staged text with the line ends of an open file.
fn content(folder: &Path, number: &str) -> Option<String> {
    let text = output(folder, |git| only_look(git).args(["cat-file", "blob", number])).ok()?;
    let (text, _) = decode(Some(text).filter(|text| text.len() <= LONGEST)?).ok()?;
    Some(text)
}

/// How Git sees all that is in a folder. The look writes nothing and starts no hook.
fn standings(folder: &Path) -> Result<Vec<Standing>, String> {
    let prefix = git(folder, |git| git.args(["rev-parse", "--show-prefix"]))?;
    let prefix = prefix.trim_end_matches(['\r', '\n']);
    let list = git(folder, |git| {
        git.args(["--no-optional-locks", "-c", "core.fsmonitor=false", "status"]);
        git.args(["--porcelain=v1", "-z", "--no-renames", "--untracked-files=normal"]);
        git.args(["--ignored=traditional", "--", "."])
    })?;
    let standing = |entry: &str| {
        let mut signs = entry.chars();
        let signs = [signs.next()?, signs.next()?];
        let path = entry.get(3..)?;
        // The folder itself can be in a new or ignored one.
        let path = path.strip_prefix(prefix).unwrap_or_default().trim_end_matches('/');
        Some(Standing { path: path.to_owned(), signs })
    };
    Ok(list.split('\0').filter_map(standing).collect())
}

/// The current branch, or the start of the current commit if it is on none.
fn branch(folder: &Path) -> Option<String> {
    let name =
        git(folder, |git| only_look(git).args(["symbolic-ref", "--quiet", "--short", "HEAD"]));
    let name =
        name.or_else(|_| git(folder, |git| only_look(git).args(["rev-parse", "--short", "HEAD"])));
    name.ok().map(|name| name.trim().to_owned())
}

fn run(path: &Path, action: Action) -> Result<Answer, String> {
    let folder = folder(path);
    match action {
        Action::Stage => {
            git(folder, |git| git.args(["--literal-pathspecs", "add", "--"]).arg(path))?;
            Ok(Answer::Done)
        }
        Action::Commit { message } => {
            git(folder, |git| git.args(["commit", "--quiet", "-m", &message]))?;
            let summary = git(folder, |git| git.args(["log", "-1", "--format=%h %s"]))?;
            Ok(Answer::Committed { summary: summary.trim().to_owned() })
        }
    }
}

/// A look is not asked for, so it starts no program that the repository names.
fn only_look(git: &mut Command) -> &mut Command {
    // A clone can lack a text, and Git would ask its server for it.
    git.args(["-c", "core.fsmonitor=false"]).env("GIT_NO_LAZY_FETCH", "1")
}

fn git(folder: &Path, fill: impl Fn(&mut Command) -> &mut Command) -> Result<String, String> {
    output(folder, fill).map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
}

/// What a command of Git prints, or the first line of what went wrong.
fn output(folder: &Path, fill: impl Fn(&mut Command) -> &mut Command) -> Result<Vec<u8>, String> {
    let mut command = Command::new("git");
    command.arg("-C").arg(folder).stdin(Stdio::null());
    // No window shows a question of Git, so it fails instead.
    command.env("GIT_TERMINAL_PROMPT", "0");
    // Git gives it to an editor for the message of a commit, and it fits only that repository.
    command.env_remove("GIT_INDEX_FILE");
    // Only the programs that Git starts have this. Elsewhere, the others are a wish of the user.
    if env::var_os("GIT_EXEC_PATH").is_some() {
        for name in OF_ONE_COMMIT {
            command.env_remove(name);
        }
    }
    let output = fill(crate::server::quiet(&mut command)).output();
    let output = output.map_err(|error| format!("Git does not run: {error}"))?;
    if output.status.success() {
        return Ok(output.stdout);
    }
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    let all = text(&output.stderr) + "\n" + &text(&output.stdout);
    let first = all.lines().find(|line| !line.trim().is_empty() && !line.starts_with("On branch"));
    Err(first.unwrap_or("Git failed without a word").to_owned())
}
