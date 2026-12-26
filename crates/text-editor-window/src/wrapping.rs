//! The soft wrapping of long lines. The wrapped text has additional line breaks, and the positions
//! of the original text can be converted to positions in it.

use std::ops::Range;

use text_editor_text::{Selection, Selections};

use crate::screen::width;

/// The width of a view of wrapped lines, which never scrolls sideways.
pub const UNLIMITED: usize = usize::MAX / 2;

/// The line breaks that the wrapping adds to a document.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Breaks {
    /// The positions of the line breaks in the wrapped text.
    laid: Vec<usize>,
    /// The positions in the original text where they are added.
    source: Vec<usize>,
}

impl Breaks {
    /// Creates the line breaks from their positions in the original text, in ascending order.
    pub fn new(source: Vec<usize>) -> Self {
        let laid = source.iter().enumerate().map(|(count, position)| position + count).collect();
        Self { laid, source }
    }

    pub const fn is_empty(&self) -> bool {
        self.source.is_empty()
    }

    /// Returns the positions in the original text where the line breaks are added.
    pub fn positions(&self) -> &[usize] {
        &self.source
    }

    /// Whether a position in the wrapped text is directly before an added line break.
    pub fn is_before_break(&self, position: usize) -> bool {
        self.laid.binary_search(&position).is_ok()
    }

    /// Converts a position in the wrapped text to one in the original text.
    pub fn source(&self, position: usize) -> usize {
        position - self.laid.partition_point(|line_break| *line_break < position)
    }

    /// Converts a position in the original text to one in the wrapped text.
    pub fn laid(&self, position: usize) -> usize {
        position + self.source.partition_point(|split| *split <= position)
    }

    /// Converts a range that is not empty to one in the wrapped text.
    pub fn laid_range(&self, range: &Range<usize>) -> Range<usize> {
        self.laid(range.start)..self.laid(range.end - 1) + 1
    }

    pub fn source_selections(&self, selections: &Selections) -> Selections {
        selections.map(|Selection { anchor, head }| Selection {
            anchor: self.source(anchor),
            head: self.source(head),
        })
    }

    pub fn laid_selections(&self, selections: &Selections) -> Selections {
        selections.map(|Selection { anchor, head }| Selection {
            anchor: self.laid(anchor),
            head: self.laid(head),
        })
    }
}

/// Returns the columns where the rows of a line start, except the first one. A row has at most
/// `room` cells, without the spaces after its last word. With `by_words`, a word is split only if
/// it is longer than a row.
pub fn row_starts(line: &str, room: usize, by_words: bool) -> Vec<usize> {
    let mut starts = Vec::new();
    let room = room.max(1);
    // The width of the row in cells, and the start and the width of its last word.
    let (mut used, mut word, mut word_cells) = (0, 0, 0);
    for (column, character) in line.chars().enumerate() {
        let cells = width(character, used);
        if by_words && matches!(character, ' ' | '\t') {
            used += cells;
            (word, word_cells) = (column + 1, 0);
            continue;
        }
        if used + cells > room && used > word_cells {
            starts.push(word);
            used = word_cells;
        }
        if used + cells > room && used > 0 {
            starts.push(column);
            (used, word, word_cells) = (0, column, 0);
        }
        used += cells;
        word_cells += cells;
    }
    starts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_position_and_its_place_in_the_rows_belong_together() {
        // The rows of `one two three` are `one `, `two ` and `three`.
        let breaks = Breaks::new(row_starts("one two three", 5, true));
        assert_eq!(breaks.positions(), [4, 8]);
        assert_eq!([0, 3, 4, 7, 8, 13].map(|at| breaks.laid(at)), [0, 3, 5, 8, 10, 15]);
        for position in 0..=13 {
            assert_eq!(breaks.source(breaks.laid(position)), position);
        }
        assert!(breaks.is_before_break(4));
        assert!(!breaks.is_before_break(5));
        assert_eq!(breaks.laid_range(&(0..4)), 0..4);
        assert_eq!(breaks.laid_range(&(4..13)), 5..15);
    }
}
