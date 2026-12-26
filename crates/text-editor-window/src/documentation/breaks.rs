//! The line breaks that the wrapping adds to a read-only document. Their text has them as line breaks,
//! so the cursor can be after the last character of a full row, and a copy of the row is complete.

use std::ops::Range;

use text_editor_text::Selections;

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
        selections.convert(|position| self.source(position))
    }

    pub fn laid_selections(&self, selections: &Selections) -> Selections {
        selections.convert(|position| self.laid(position))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wrapping::Wrap;

    #[test]
    fn a_position_and_its_place_in_the_rows_belong_together() {
        // The rows of `one two three` are `one `, `two ` and `three`.
        let wrap = Wrap { room: 5, by_words: true, first: 0 };
        let breaks = Breaks::new(wrap.starts("one two three").collect());
        assert_eq!(breaks.source, [4, 8]);
        assert_eq!([0, 3, 4, 7, 8, 13].map(|at| breaks.laid(at)), [0, 3, 5, 8, 10, 15]);
        for position in 0..=13 {
            assert_eq!(breaks.source(breaks.laid(position)), position);
        }
        assert_eq!(breaks.laid_range(&(0..4)), 0..4);
        assert_eq!(breaks.laid_range(&(4..13)), 5..15);
    }
}
