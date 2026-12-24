use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{Sender, channel};
use std::thread;

use text_editor_protocol::{Answer, Problem, Reply};

/// What Git does with a file and its repository.
#[derive(Debug)]
pub enum Action {
    Stage,
    Commit { message: String },
}

/// Runs Git on a thread of its own, one command after the other. A hook can take long.
#[derive(Debug)]
pub struct Git {
    jobs: Sender<(u64, PathBuf, Action)>,
}

impl Git {
    pub fn new(reply: impl Fn(Reply) + Send + 'static) -> Self {
        let (jobs, waiting) = channel::<(u64, PathBuf, Action)>();
        thread::spawn(move || {
            for (id, path, action) in waiting {
                reply(Reply { id, result: run(&path, action).map_err(Problem::System) });
            }
        });
        Self { jobs }
    }

    /// Answers the call with this number later.
    pub fn start(&self, id: u64, path: PathBuf, action: Action) {
        let _ = self.jobs.send((id, path, action));
    }
}

fn run(path: &Path, action: Action) -> Result<Answer, String> {
    let folder = path.parent().unwrap_or(path);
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
