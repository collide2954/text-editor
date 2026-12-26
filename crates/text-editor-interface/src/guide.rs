//! The list of the keys that can follow an incomplete key sequence.

use serde::{Deserialize, Serialize};

use crate::Line;

/// An incomplete key sequence of the user, such as `C-x`, and the room for the list of the keys that
/// can follow.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pending {
    /// The number of this message, for the [`Guide`] that replies to it.
    pub number: u32,
    /// The keys that the user has pressed, such as `C-x p`.
    pub keys: String,
    /// The commands whose keys start with this sequence, in the order of their keys.
    pub next: Vec<Binding>,
    /// The width of the window in cells.
    pub width: u16,
    /// The maximum number of lines in the list.
    pub lines: u16,
}

/// A command and its keys.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Binding {
    /// The keys that are missing, such as `p s` after `C-x`.
    pub keys: String,
    /// The name of the command.
    pub command: String,
    pub help: String,
}

/// The list above the minibuffer while a key sequence is incomplete. It never takes the keyboard
/// focus, and the editor closes it as soon as the sequence ends.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Guide {
    /// The number of the [`Pending`] message. The editor ignores a list for an older one.
    pub number: u32,
    /// Without lines, no list is visible.
    pub lines: Vec<Line>,
    /// The text at the right end of the minibuffer, such as the number of the page.
    pub note: String,
}
