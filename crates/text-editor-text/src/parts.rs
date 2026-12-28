use std::ops::Range;

use crate::{Change, Side};

/// Ranges of a document in their order, which move with its text and never overlap. Text inserted at an
/// end of a part belongs to it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Parts {
    ranges: Vec<Range<usize>>,
}

impl Parts {
    /// The ranges have to be in the order of the document, without an overlap.
    pub const fn new(ranges: Vec<Range<usize>>) -> Self {
        Self { ranges }
    }

    pub fn ranges(&self) -> &[Range<usize>] {
        &self.ranges
    }

    /// Returns the index of the part that contains the whole range. Of two parts that touch, the first
    /// one contains the position between them.
    pub fn find(&self, range: &Range<usize>) -> Option<usize> {
        let next = self.ranges.partition_point(|part| part.end < range.start);
        let part = self.ranges.get(next)?;
        (part.start <= range.start && range.end <= part.end).then_some(next)
    }

    /// Moves the parts with the text of a change.
    pub fn follow(&mut self, change: &Change) {
        let Some(first) = change.edits().first().map(|edit| edit.range.start) else { return };
        let next = self.ranges.partition_point(|part| part.end < first);
        let mut end = 0;
        for part in &mut self.ranges[next..] {
            let start = change.map(part.start, Side::Before).max(end);
            end = change.map(part.end, Side::After).max(start);
            *part = start..end;
        }
    }
}
