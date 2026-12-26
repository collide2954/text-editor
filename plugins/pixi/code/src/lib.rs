//! The tasks, environments, packages and manifests of [Pixi](https://pixi.sh) for the editor.
//!
//! This crate starts no program and opens no file. It gets both from a [`System`], because the
//! plugin is a WebAssembly component. [`run`] is the plugin, and the rest returns lists, questions
//! and commands as data.
//!
//! Each run of `pixi` can run code of the project, even `pixi info` and `pixi list`: the project can
//! allow the virtual package detectors of its channels in `.pixi/config.toml`. So the user must trust
//! the project before [`System::run`] or a command from this crate starts anything. Without trust,
//! [`Project::of`] and [`Manifest`] still work, since they only read text.

mod check;
mod environment;
mod manifest;
mod outline;
mod package;
mod path;
mod plan;
mod plugin;
mod project;
mod search;
mod task;

pub use check::{Finding, Severity};
pub use environment::{Contents, Environment, Package, State};
pub use manifest::{Completion, Dependency, Group, Item, Manifest, Source, Table};
pub use package::{Change, update};
pub use plan::{Plan, install};
pub use plugin::run;
pub use project::Project;
pub use search::Found;
pub use task::{Argument, Task};

#[cfg(target_os = "wasi")]
text_editor_interface::plugin!(start);

#[cfg(target_os = "wasi")]
fn start() -> std::io::Result<()> {
    text_editor_interface::run(run)
}

/// The files and programs outside this crate.
pub trait System {
    /// Returns the text of a file, or `None` if it cannot be read.
    fn read(&self, file: &str) -> impl Future<Output = Option<String>>;

    /// Returns the names of the files and folders in a folder. A folder that cannot be read has
    /// none.
    fn names(&self, folder: &str) -> impl Future<Output = Vec<String>>;

    /// Runs `pixi` without a terminal and waits for its end. The error is a message, for example if
    /// the program is missing or not allowed. A caller that drops the future ends the program.
    fn run(&self, call: &Call) -> impl Future<Output = Result<Output, String>>;
}

/// A run of `pixi` whose output this crate reads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Call {
    pub arguments: Vec<String>,
    /// The folder to start in.
    pub folder: String,
    /// The environment variables to set.
    pub variables: Vec<(String, String)>,
}

/// The result of a [`Call`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Output {
    /// Whether the exit status is zero.
    pub is_success: bool,
    pub output: String,
    pub errors: String,
}
