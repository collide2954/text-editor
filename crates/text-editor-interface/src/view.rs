//! The views of a plugin. The editor draws them, scrolls them and moves the cursor in them.

use serde::{Deserialize, Serialize};

use crate::PictureId;

/// The ID of a view, which the plugin chooses.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ViewId(pub u32);

/// A buffer with the lines of a plugin.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct View {
    pub id: ViewId,
    /// The name of the buffer, which `C-x b` also lists.
    pub name: String,
    /// The kind of the view. The manifest has the keys for each kind.
    pub kind: String,
    /// The part of the mode line for the plugin, such as the state of the connection.
    pub status: String,
    /// Whether the view has something that would be lost if the user closed it.
    pub is_unfinished: bool,
    pub lines: Vec<Line>,
    /// The input at the end of the view.
    pub input: Option<Input>,
}

/// The part of a view that the user can edit.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Input {
    /// The text before the input, such as `> `.
    pub prompt: String,
    pub text: String,
}

/// A line that the user cannot edit.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Line {
    pub pieces: Vec<Piece>,
    /// The thing that the line shows, such as a message. Several lines can have the same item. The
    /// cursor stays at its item when other lines change.
    pub item: Option<u64>,
    pub strip: Option<Strip>,
}

/// A part of a line with one look.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Piece {
    /// The cell where the text starts. A cell has the width of one Latin letter.
    pub cell: u16,
    pub text: String,
    pub tone: Tone,
}

impl Piece {
    /// Returns a text that starts at the cell `start`.
    pub fn new(start: usize, text: impl Into<String>, tone: Tone) -> Self {
        Self { cell: cell(start), text: text.into(), tone }
    }
}

/// Returns the number of a cell for a [`Piece`].
pub fn cell(count: usize) -> u16 {
    u16::try_from(count).unwrap_or(u16::MAX)
}

/// The look of a piece. The theme of the user has the color for each one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Tone {
    #[default]
    Plain,
    /// Secondary text, such as a time.
    Quiet,
    /// Something that the user has not seen yet.
    New,
    /// A problem.
    Wrong,
    /// A title, such as the name of a column.
    Head,
    /// A value that differs from the one that it is compared with.
    Differs,
    /// A gray bar in place of a text that is still loading. The text is spaces.
    Pending,
}

/// A row of a picture. The picture covers the same cells in several lines. It also covers the pieces
/// that start there, which are visible until the picture arrives.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Strip {
    pub picture: PictureId,
    pub cell: u16,
    /// The size of the whole picture in cells.
    pub width: u16,
    /// The number of lines of the whole picture.
    pub height: u16,
    /// The row of the picture in this line.
    pub row: u16,
}

/// The place of the cursor when the user runs a command.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Place {
    pub view: ViewId,
    pub line: u32,
    /// The item of the line, or `None` in the input.
    pub item: Option<u64>,
    /// The text of the input.
    pub input: Option<String>,
    /// The position of the cursor in the input, in bytes.
    pub cursor: Option<u32>,
}

/// Returns the first line that differs, the end of the lines that differ in `old`, and the lines
/// that replace them, or `None` if nothing differs. This is for [`FromPlugin::Change`].
///
/// [`FromPlugin::Change`]: crate::FromPlugin::Change
pub fn difference(old: &[Line], new: &[Line]) -> Option<(u32, u32, Vec<Line>)> {
    let same = old.iter().zip(new).take_while(|(one, other)| one == other).count();
    let most = old.len().min(new.len()) - same;
    let ends = old.iter().rev().zip(new.iter().rev()).take(most);
    let last = ends.take_while(|(one, other)| one == other).count();
    let (end, new_end) = (old.len() - last, new.len() - last);
    let number = |count: usize| u32::try_from(count).unwrap_or(u32::MAX);
    (same < end || same < new_end).then(|| (number(same), number(end), new[same..new_end].to_vec()))
}
