use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::thread;

use text_editor_protocol::{Answer, Event, FileId, Problem, Reply};

/// What Git does with a file and its repository.
#[derive(Debug)]
pub enum Action {
    Stage,
    Commit { message: String },
}

#[derive(Debug)]
enum Job {
    Act(u64, FileId, PathBuf, Action),
    Look(FileId, PathBuf),
    Forget(FileId),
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
    ) -> Self {
        let (jobs, waiting) = channel();
        let watch = Watch { tell, looks: BTreeMap::new() };
        thread::spawn(move || watch.work(&waiting, &reply));
        Self { jobs }
    }

    /// Answers the call with this number later.
    pub fn start(&self, id: u64, file: FileId, path: PathBuf, action: Action) {
        let _ = self.jobs.send(Job::Act(id, file, path, action));
    }

    /// Tells the state of the repository of a file, once the other work is done.
    pub fn look(&self, file: FileId, path: PathBuf) {
        let _ = self.jobs.send(Job::Look(file, path));
    }

    pub fn forget(&self, file: FileId) {
        let _ = self.jobs.send(Job::Forget(file));
    }
}

struct Watch<Tell> {
    tell: Tell,
    /// The files to look at.
    looks: BTreeMap<FileId, PathBuf>,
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
                Ok(Job::Act(id, file, path, action)) => {
                    reply(Reply { id, result: run(&path, action).map_err(Problem::System) });
                    self.looks.insert(file, path);
                }
                Ok(Job::Look(file, path)) => {
                    self.looks.insert(file, path);
                }
                Ok(Job::Forget(file)) => {
                    self.looks.remove(&file);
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
        let branch = branch(&folder);
        for file in files.into_keys() {
            (self.tell)(Event::Branch { file, branch: branch.clone() });
        }
    }
}

fn folder(path: &Path) -> &Path {
    path.parent().unwrap_or(path)
}

/// The current branch, or the start of the current commit if it is on none.
fn branch(folder: &Path) -> Option<String> {
    let name = git(folder, |git| git.args(["symbolic-ref", "--quiet", "--short", "HEAD"]));
    let name = name.or_else(|_| git(folder, |git| git.args(["rev-parse", "--short", "HEAD"])));
    name.ok().map(|name| name.trim().to_owned())
}

fn run(path: &Path, action: Action) -> Result<Answer, String> {
    let folder = folder(path);
    match action {
        Action::Stage => {
            git(folder, |git| git.args(["add", "--"]).arg(path))?;
            Ok(Answer::Done)
        }
        Action::Commit { message } => {
            git(folder, |git| git.args(["commit", "--quiet", "-m", &message]))?;
            let summary = git(folder, |git| git.args(["log", "-1", "--format=%h %s"]))?;
            Ok(Answer::Committed { summary: summary.trim().to_owned() })
        }
    }
}

fn git(folder: &Path, fill: impl Fn(&mut Command) -> &mut Command) -> Result<String, String> {
    let mut command = Command::new("git");
    command.arg("-C").arg(folder).stdin(Stdio::null());
    // No window shows a question of Git, so it fails instead.
    command.env("GIT_TERMINAL_PROMPT", "0");
    let output = fill(crate::server::quiet(&mut command)).output();
    let output = output.map_err(|error| format!("Git does not run: {error}"))?;
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    if output.status.success() {
        return Ok(text(&output.stdout));
    }
    let all = text(&output.stderr) + "\n" + &text(&output.stdout);
    let first = all.lines().find(|line| !line.trim().is_empty() && !line.starts_with("On branch"));
    Err(first.unwrap_or("Git failed without a word").to_owned())
}
