//! The window without its drawing: keys, commands, prompts and the open file.

mod catalog;
mod colors;
mod command;
mod completion;
mod connection;
mod diff;
mod differences;
mod documentation;
mod editor;
mod file;
mod key;
mod mode;
mod moves;
mod plugins;
mod question;
mod releases;
mod screen;
mod shelf;
mod terminal;

pub use command::{Command, DEFAULT_KEYS};
pub use completion::ListPane;
pub use connection::{Connection, News, install, start_command};
pub use differences::Novelty;
pub use documentation::DocumentationPane;
pub use editor::{Editor, Effect, Here, Prompt};
pub use key::{Key, Name, UnknownKey};
pub use mode::ModeLine;
pub use moves::Moves;
pub use plugins::{Download, PluginJob, PluginNews, Plugins};
pub use releases::Release;
pub use screen::length as cells;
pub use screen::{Fringe, Mark, Pane, Part, Row, Screen};
pub use terminal::{TerminalPane, rest};
pub use text_editor_plugin::data_folder;
pub use text_editor_protocol::{Grid, Hue, Kind, Run};
