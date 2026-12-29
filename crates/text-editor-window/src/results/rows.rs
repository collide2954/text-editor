//! The places in a file of the lines that the results of a search show.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use text_editor_text::{Change, Edit, Parts, Side, Text};

/// The parts of a file in the results that the file still has. A part is one or more complete lines, or a
/// piece of a long line.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Rows {
    /// The numbers of the parts, in ascending order.
    numbers: Vec<usize>,
    places: Parts,
}

/// The parts that a change of the file has touched.
#[derive(Clone, Debug, Default)]
pub struct Touched {
    pub numbers: BTreeSet<usize>,
    /// Whether the change has cut or joined the lines of a part. An undo cannot tell which text belonged
    /// to it.
    pub has_cut: bool,
}

impl Rows {
    pub fn new(ranges: Vec<Range<usize>>) -> Self {
        Self { numbers: (0..ranges.len()).collect(), places: Parts::new(ranges) }
    }

    /// Returns the place of a part, or `None` if the file no longer has it.
    pub fn get(&self, number: usize) -> Option<Range<usize>> {
        let index = self.numbers.binary_search(&number).ok()?;
        self.places.ranges().get(index).cloned()
    }

    pub fn iter(&self) -> impl Iterator<Item = (usize, Range<usize>)> {
        self.numbers.iter().copied().zip(self.places.ranges().iter().cloned())
    }

    /// Follows a change whose edits are all inside the parts.
    pub fn follow(&mut self, change: &Change) {
        self.places.follow(change);
    }

    /// Follows any change of the file from `old` to `new`. `is_piece` tells for both ends of each part
    /// whether the line continues there.
    pub fn follow_file(
        &mut self,
        change: &Change,
        old: &Text,
        new: &Text,
        is_piece: &[[bool; 2]],
    ) -> Touched {
        let change = by_lines(change, old);
        let ranges = self.places.ranges();
        let mut touched = Touched::default();
        let mut cuts: BTreeMap<usize, [bool; 2]> = BTreeMap::new();
        for edit in change.edits() {
            let Range { start, end } = edit.range;
            let first = ranges.partition_point(|part| part.end < start);
            let parts = ranges[first..].iter().take_while(|part| part.start <= end);
            for (index, part) in (first..).zip(parts) {
                touched.numbers.insert(self.numbers[index]);
                if start < end && (start < part.start || part.end < end) {
                    let cut = cuts.entry(index).or_default();
                    cut[0] |= start < part.start;
                    cut[1] |= part.end < end;
                }
            }
        }
        if cuts.is_empty() {
            self.places.follow(&change);
            return touched;
        }
        touched.has_cut = true;
        let mut kept: Vec<(usize, Range<usize>)> = Vec::with_capacity(ranges.len());
        for (index, (number, part)) in self.iter().enumerate() {
            let last = kept.last().map(|(_, range)| range.end);
            let cut = cuts.get(&index);
            let [from, to] = cut.map_or([Side::Before, Side::After], |[start, end]| {
                [
                    if *start { Side::After } else { Side::Before },
                    if *end { Side::Before } else { Side::After },
                ]
            });
            let range = change.map(part.start, from)..change.map(part.end, to);
            let range = if cut.is_some() {
                complete(&range, part.is_empty(), last, new, is_piece[number])
            } else {
                let start = range.start.max(last.unwrap_or(0));
                Some(start..range.end.max(start))
            };
            kept.extend(range.map(|range| (number, range)));
        }
        let (numbers, ranges) = kept.into_iter().unzip();
        (self.numbers, self.places) = (numbers, Parts::new(ranges));
        touched
    }
}

/// Returns the complete lines of the text that is left of a part, or `None` if nothing is left. `last` is the
/// end of the part before it, whose line cannot belong to both.
fn complete(
    left: &Range<usize>,
    was_empty: bool,
    last: Option<usize>,
    text: &Text,
    is_piece: [bool; 2],
) -> Option<Range<usize>> {
    let line = |position: usize| text.place(position).line;
    let is_line = |position: usize| {
        let line = line(position);
        text.line_start(line) == text.line_end(line)
    };
    if left.start > left.end || left.is_empty() && !(was_empty && is_line(left.start)) {
        return None;
    }
    let start = if is_piece[0] { left.start } else { text.line_start(line(left.start)) };
    let end = if is_piece[1] { left.end } else { text.line_end(line(left.end)) };
    let start = match last {
        Some(last) if is_piece[0] => start.max(last),
        Some(last) if line(last) >= line(start) => text.line_end(line(last)) + 1,
        _ => start,
    };
    (start <= end).then_some(start..end)
}

/// Splits an edit that replaces lines with the same number of lines, so that each line keeps its place.
fn by_lines<'a>(change: &'a Change, old: &Text) -> Cow<'a, Change> {
    if !change.edits().iter().any(|edit| edit.text.contains('\n')) {
        return Cow::Borrowed(change);
    }
    let mut edits = Vec::new();
    for edit in change.edits() {
        let before = old.slice(edit.range.clone());
        if before.matches('\n').count() != edit.text.matches('\n').count() {
            edits.push(edit.clone());
            continue;
        }
        let mut start = edit.range.start;
        for (before, after) in before.split('\n').zip(edit.text.split('\n')) {
            let end = start + before.chars().count();
            if before != after {
                edits.push(Edit::new(start..end, after));
            }
            start = end + 1;
        }
    }
    Change::new(edits).map_or(Cow::Borrowed(change), Cow::Owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    const OLD: &str = "one\ntwo\n\nfour\nfive";

    /// Returns the text of each part after an edit. The parts are the lines with these numbers.
    fn after(lines: &[usize], edit: Edit) -> Vec<(usize, String)> {
        let old = Text::from(OLD);
        let ranges = lines.iter().map(|line| old.line_start(*line)..old.line_end(*line));
        let mut rows = Rows::new(ranges.collect());
        let change = Change::new(vec![edit]).unwrap();
        let mut new = old.clone();
        change.apply(&mut new).unwrap();
        rows.follow_file(&change, &old, &new, &vec![[false; 2]; lines.len()]);
        rows.iter().map(|(number, range)| (number, new.slice(range))).collect()
    }

    fn own<const N: usize>(rows: [(usize, &str); N]) -> Vec<(usize, String)> {
        rows.map(|(number, text)| (number, text.to_owned())).into()
    }

    #[test]
    fn a_deleted_line_is_no_part() {
        assert_eq!(after(&[0, 1, 3], Edit::new(4..8, "")), own([(0, "one"), (2, "four")]));
        assert_eq!(after(&[0, 1, 3], Edit::new(3..7, "")), own([(0, "one"), (2, "four")]));
        assert_eq!(after(&[0, 1], Edit::new(0..18, "")), own([]));
        // An empty line stays if only the line before it goes.
        assert_eq!(after(&[1, 2, 3], Edit::new(4..8, "")), own([(1, ""), (2, "four")]));
        assert_eq!(after(&[2, 3], Edit::new(8..9, "")), own([(1, "four")]));
    }

    #[test]
    fn a_part_is_always_complete_lines() {
        assert_eq!(after(&[1, 3], Edit::new(3..4, "")), own([(0, "onetwo"), (1, "four")]));
        assert_eq!(after(&[0, 1, 3], Edit::new(3..4, "")), own([(0, "onetwo"), (2, "four")]));
        assert_eq!(after(&[1, 3], Edit::new(2..5, "-")), own([(0, "on-wo"), (1, "four")]));
        assert_eq!(after(&[1, 4], Edit::new(5..11, "x\ny\nz")), own([(0, "tx"), (1, "five")]));
        // A break in a line belongs to its part.
        assert_eq!(after(&[1], Edit::new(5..5, "\n")), own([(0, "t\nwo")]));
    }

    #[test]
    fn replaced_lines_keep_their_places() {
        let edit = Edit::new(0..13, "ONE\nTWO\n\nFOUR");
        assert_eq!(after(&[0, 1, 3], edit), own([(0, "ONE"), (1, "TWO"), (2, "FOUR")]));
        assert_eq!(after(&[1, 4], Edit::new(0..13, "new\nlines")), own([(1, "five")]));
    }
}
