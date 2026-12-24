//! The window without its drawing: keys, commands, prompts and the open file.

mod colors;
mod command;
mod completion;
mod connection;
mod diff;
mod documentation;
mod editor;
mod file;
mod key;
mod question;
mod screen;
mod terminal;

pub use command::{Command, DEFAULT_KEYS};
pub use completion::ListPane;
pub use connection::{Connection, News, install, start_command};
pub use documentation::DocumentationPane;
pub use editor::{Editor, Effect, Here, Prompt};
pub use key::{Key, Name, UnknownKey};
pub use screen::length as cells;
pub use screen::{Mark, Part, Row, Screen};
pub use terminal::TerminalPane;
pub use text_editor_protocol::{Grid, Hue, Kind, Run};
