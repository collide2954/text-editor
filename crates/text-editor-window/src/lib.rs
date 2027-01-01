//! The state of the window, without its rendering: key bindings, commands, prompts and open files.

mod blocks;
mod buttons;
mod catalog;
mod colors;
mod command;
mod completion;
mod conflicts;
mod connection;
mod diff;
mod differences;
mod documentation;
mod editor;
mod file;
mod fuzzy;
mod git_view;
mod heights;
mod indent;
mod journal;
mod key;
mod last_session;
mod link;
mod listing;
mod mode;
mod moves;
mod panes;
mod path;
mod picture;
mod plugin_view;
mod plugins;
mod prose;
mod question;
mod recent;
mod releases;
mod results;
mod screen;
mod settings;
mod shelf;
mod swatch;
mod terminal;
mod wrapping;

pub use buttons::RowButton;
pub use command::{Command, DEFAULT_KEYS};
pub use completion::ListPane;
pub use conflicts::Version;
pub use connection::{Connection, News};
pub use diff::{DiffKind, DiffLine};
pub use differences::Novelty;
pub use documentation::DocumentationPane;
pub use editor::{Editor, Effect, Here, KeyTable, Prompt};
pub use journal::{Journal, JournalJob, JournalNews, JournalReader, Owner};
pub use key::{Key, Name, UnknownKey};
pub use link::Link;
pub use listing::{Icon, Piece, RowIcon, Tone};
pub use mode::{Field, FileState, ModeLine, ServerMark};
pub use moves::Moves;
pub use panes::{Direction, Extent, Layout, PaneId, Slot};
pub use picture::{Gap, Picture, PictureRow};
pub use plugins::{
    Active, Code, Contents, Download, ModeLinePlugin, PluginFile, PluginJob, PluginNews, Plugins,
    Theme,
};
pub use recent::Recent;
pub use releases::Release;
pub use screen::{
    DIGITS, FilePane, Found, Fringe, Hint, Label, Mark, Number, Pane, Part, Row, Screen,
};
pub use screen::{cut, cut_start, length as cells};
pub use settings::Settings;
pub use swatch::Swatch;
pub use terminal::TerminalPane;
pub use text_editor_plugin::keys::Cursor;
pub use text_editor_plugin::{
    CodeCommand, KeysFile, LineButton, ModeBar, ModeField, ModeFill, ModeItem, ModeLineFile,
    ModeSpace, ModeTone, Rgb, ThemeColors, ThemeEdge, ThemeFile, ThemeSpace, data_folder,
    settings_folder,
};
pub use text_editor_protocol::{Grid, Hue, Kind, Run, Scrollback};
