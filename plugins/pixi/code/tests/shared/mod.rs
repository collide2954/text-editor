#![allow(dead_code, reason = "each test program uses a part of it")]

pub mod window;

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fs;
use std::future::ready;
use std::path::PathBuf;
use std::pin::pin;
use std::process::Command;
use std::task::{Context, Poll, Waker};

use text_editor_pixi::{Call, Output, System};

/// Returns the result of a function that never waits, because its system has each result at once.
pub fn now<T>(work: impl Future<Output = T>) -> T {
    match pin!(work).poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(result) => result,
        Poll::Pending => panic!("the work waits"),
    }
}

/// Files, folders and outputs in memory.
#[derive(Default)]
pub struct Recorded {
    pub files: BTreeMap<String, String>,
    pub folders: BTreeMap<String, Vec<String>>,
    /// The output for the start of the arguments, such as `task list`.
    pub outputs: Vec<(&'static str, Output)>,
    pub calls: RefCell<Vec<String>>,
}

impl Recorded {
    /// A computer with one manifest and no `pixi`.
    pub fn with(manifest: &str, text: &str) -> Self {
        Self { files: [(manifest.into(), text.into())].into(), ..Self::default() }
    }

    pub fn output(mut self, arguments: &'static str, output: &str) -> Self {
        let output = Output { is_success: true, output: output.into(), errors: String::new() };
        self.outputs.push((arguments, output));
        self
    }

    pub fn error(mut self, arguments: &'static str, errors: &str) -> Self {
        let output = Output { is_success: false, output: String::new(), errors: errors.into() };
        self.outputs.push((arguments, output));
        self
    }

    pub fn folder(mut self, folder: &str, names: &[&str]) -> Self {
        self.folders.insert(folder.into(), names.iter().map(|&name| name.into()).collect());
        self
    }
}

impl System for Recorded {
    fn read(&self, file: &str) -> impl Future<Output = Option<String>> {
        ready(self.files.get(file).cloned())
    }

    fn names(&self, folder: &str) -> impl Future<Output = Vec<String>> {
        ready(self.folders.get(folder).cloned().unwrap_or_default())
    }

    fn run(&self, call: &Call) -> impl Future<Output = Result<Output, String>> {
        let arguments = call.arguments.join(" ");
        self.calls.borrow_mut().push(arguments.clone());
        let found = self.outputs.iter().find(|(start, _)| arguments.starts_with(start));
        let output = found.map(|(_, output)| output.clone());
        ready(output.ok_or_else(|| format!("no pixi for {arguments}")))
    }
}

/// The files and the `pixi` of this computer.
pub struct Computer {
    pub pixi: PathBuf,
}

impl Computer {
    /// Returns `pixi` from the variable `TEXT_EDITOR_PIXI`, or the one in `PATH`.
    pub fn new() -> Self {
        let pixi = std::env::var_os("TEXT_EDITOR_PIXI").unwrap_or_else(|| "pixi".into());
        Self { pixi: pixi.into() }
    }

    /// Runs a command that this crate returns, as the terminal of the editor does.
    pub fn command(&self, folder: &str, words: &[String]) -> Output {
        assert_eq!(words[0], "pixi");
        let arguments = words[1..].to_vec();
        now(self.run(&Call { arguments, folder: folder.into(), variables: Vec::new() })).unwrap()
    }
}

impl System for Computer {
    fn read(&self, file: &str) -> impl Future<Output = Option<String>> {
        ready(fs::read_to_string(file).ok())
    }

    fn names(&self, folder: &str) -> impl Future<Output = Vec<String>> {
        let entries = fs::read_dir(folder).into_iter().flatten().flatten();
        ready(entries.filter_map(|entry| entry.file_name().into_string().ok()).collect())
    }

    fn run(&self, call: &Call) -> impl Future<Output = Result<Output, String>> {
        let mut command = Command::new(&self.pixi);
        // An active environment would be the default for some commands.
        for (name, _) in std::env::vars().filter(|(name, _)| name.starts_with("PIXI_")) {
            if name != "PIXI_CACHE_DIR" && name != "PIXI_HOME" {
                command.env_remove(name);
            }
        }
        command.args(&call.arguments).current_dir(&call.folder).envs(call.variables.clone());
        let output = command.output().map_err(|error| format!("pixi: {error}"));
        ready(output.map(|output| Output {
            is_success: output.status.success(),
            output: String::from_utf8_lossy(&output.stdout).into_owned(),
            errors: String::from_utf8_lossy(&output.stderr).into_owned(),
        }))
    }
}
