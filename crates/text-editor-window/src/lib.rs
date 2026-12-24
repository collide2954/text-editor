//! The window without its drawing: keys, commands, prompts and the open file.

mod colors;
mod command;
mod connection;
mod editor;
mod key;
mod screen;

pub use command::{Command, DEFAULT_KEYS};
pub use connection::{Connection, News, install, start_command};
pub use editor::{Editor, Effect, Prompt};
pub use key::{Key, Name, UnknownKey};
pub use screen::{Mark, Part, Row, Screen};
pub use text_editor_protocol::Kind;
