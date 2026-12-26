use std::fmt;
use std::ops::Range;

use serde::{Deserialize, Serialize};

use crate::Text;

/// Minimum number of characters in the document for each edit of a change. Below it, one rebuild of
/// the document is faster than separate edits.
const FEW: usize = 500;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Edit {
    pub range: Range<usize>,
    pub text: String,
}

impl Edit {
    pub fn new(range: Range<usize>, text: impl Into<String>) -> Self {
        Self { range, text: text.into() }
    }

    fn inserted(&self) -> usize {
        self.text.chars().count()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChangeError {
    Overlap,
    OutOfBounds,
}

impl fmt::Display for ChangeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Overlap => "two edits of one change overlap",
            Self::OutOfBounds => "an edit is outside the document",
        })
    }
}

impl std::error::Error for ChangeError {}

/// The side of the inserted text on which a position at the insertion point ends up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Before,
    After,
}

/// A set of edits that apply at the same time. Each range refers to the document before the change.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "Vec<Edit>", into = "Vec<Edit>")]
pub struct Change {
    edits: Vec<Edit>,
}

impl TryFrom<Vec<Edit>> for Change {
    type Error = ChangeError;

    fn try_from(edits: Vec<Edit>) -> Result<Self, ChangeError> {
        Self::new(edits)
    }
}

impl From<Change> for Vec<Edit> {
    fn from(change: Change) -> Self {
        change.edits
    }
}

impl Change {
    pub fn new(mut edits: Vec<Edit>) -> Result<Self, ChangeError> {
        edits.sort_by_key(|edit| (edit.range.start, edit.range.end));
        let inverted = edits.iter().any(|edit| edit.range.start > edit.range.end);
        let overlap = edits.windows(2).any(|pair| pair[1].range.start < pair[0].range.end);
        if inverted || overlap { Err(ChangeError::Overlap) } else { Ok(Self { edits }) }
    }

    pub fn edits(&self) -> &[Edit] {
        &self.edits
    }

    /// Moves all edits by the distance from `old` to `new`. All of them are after `old`.
    pub(crate) fn shift(&mut self, old: usize, new: usize) {
        for Edit { range, .. } in &mut self.edits {
            let shift = |position: usize| (position + new).saturating_sub(old);
            *range = shift(range.start)..shift(range.end);
        }
    }

    pub fn is_empty(&self) -> bool {
        self.edits.iter().all(|edit| edit.range.is_empty() && edit.text.is_empty())
    }

    /// Applies the change and returns its inverse, which undoes it.
    pub fn apply(&self, text: &mut Text) -> Result<Self, ChangeError> {
        if self.edits.last().is_some_and(|edit| edit.range.end > text.len()) {
            return Err(ChangeError::OutOfBounds);
        }
        let mut inverse = Vec::with_capacity(self.edits.len());
        let (mut added, mut removed) = (0, 0);
        for edit in &self.edits {
            let start = edit.range.start + added - removed;
            let inserted = edit.inserted();
            inverse.push(Edit::new(start..start + inserted, text.slice(edit.range.clone())));
            added += inserted;
            removed += edit.range.len();
        }
        if self.edits.len() > text.len() / FEW {
            text.replace_all(self.edits.iter().map(|edit| (&edit.range, edit.text.as_str())));
        } else {
            for edit in self.edits.iter().rev() {
                text.replace(edit.range.clone(), &edit.text);
            }
        }
        Ok(Self { edits: inverse })
    }

    /// Maps a position in the document before the change to the position after it.
    pub fn map(&self, position: usize, side: Side) -> usize {
        let (mut added, mut removed) = (0, 0);
        for edit in &self.edits {
            let Range { start, end } = edit.range;
            if position < start {
                break;
            }
            let new_start = start + added - removed;
            let stays = side == Side::Before || start < end && position == start;
            if position == start && stays {
                return new_start;
            }
            if position < end {
                return if stays { new_start } else { new_start + edit.inserted() };
            }
            added += edit.inserted();
            removed += end - start;
        }
        position + added - removed
    }
}
