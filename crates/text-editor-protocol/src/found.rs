//! The matches of a search in a project.

use std::ops::Range;

use serde::{Deserialize, Serialize};

/// A file with matches.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FoundFile {
    /// The path relative to the project, with `/` as the separator.
    pub path: String,
    pub parts: Vec<FoundPart>,
}

/// The lines around one or more matches, without the last line break. A line of more than about 2,000 bytes is cut.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FoundPart {
    /// The number of the first line in the file, counted from 0.
    pub line: usize,
    /// The position of the text in the file, in characters.
    pub start: usize,
    pub text: String,
    /// The matches as positions in `text`.
    pub matches: Vec<Range<usize>>,
    /// Whether the line continues before and after `text`.
    pub is_piece: [bool; 2],
}
