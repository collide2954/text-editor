use std::ops::Range;

use text_editor_protocol::Difference;
use text_editor_text::{Change, Text};

/// The status of a line that differs from the staged version.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Novelty {
    New,
    Changed,
}

/// The lines that differ from the staged version. An edit shifts them immediately, and the
/// host sends recomputed ones soon.
#[derive(Clone, Debug, Default)]
pub struct Differences {
    list: Vec<Difference>,
}

impl Differences {
    pub fn receive(&mut self, list: Vec<Difference>) {
        self.list = list;
    }

    /// Shifts the differences with a change. `text` is the content before the change.
    pub fn follow(&mut self, text: &Text, change: &Change) {
        for edit in change.edits().iter().rev() {
            let (start, end) = (text.place(edit.range.start).line, text.place(edit.range.end).line);
            let new = edit.text.matches('\n').count();
            if self.list.is_empty() || start == end && new == 0 {
                continue;
            }
            let moved = |line: usize| match line {
                _ if line <= start => line,
                _ if line <= end => start + new,
                _ => line + new - (end - start),
            };
            for Difference { lines, .. } in &mut self.list {
                *lines = moved(lines.start)..moved(lines.end);
            }
        }
        self.list.retain(|found| found.removed > 0 || !found.lines.is_empty());
    }

    /// Returns the status of a line, and whether lines were deleted before it.
    pub fn line(&self, line: usize) -> (Option<Novelty>, bool) {
        let first = self.list.partition_point(|found| found.lines.end < line);
        let mut found = (None, false);
        let near = self.list[first..].iter().take_while(|found| found.lines.start <= line);
        for Difference { lines, removed } in near {
            let Range { start, .. } = *lines;
            if lines.is_empty() {
                found.1 |= start == line;
            } else if lines.contains(&line) {
                found.0 = Some(if *removed == 0 { Novelty::New } else { Novelty::Changed });
            }
        }
        found
    }
}

#[cfg(test)]
mod tests {
    use text_editor_text::Edit;

    use super::*;

    fn differences() -> Differences {
        let list = [(1..3, 0), (5..6, 2), (8..8, 1)];
        let list = list.map(|(lines, removed)| Difference { lines, removed });
        Differences { list: list.to_vec() }
    }

    fn lines(differences: &Differences) -> Vec<(usize, usize)> {
        differences.list.iter().map(|found| (found.lines.start, found.lines.end)).collect()
    }

    #[test]
    fn a_line_is_new_changed_or_after_a_gap() {
        let differences = differences();
        let found: Vec<_> = (0..9).map(|line| differences.line(line)).collect();
        let (new, changed) = ((Some(Novelty::New), false), (Some(Novelty::Changed), false));
        let same = (None, false);
        assert_eq!(found, [same, new, new, same, same, changed, same, same, (None, true)]);
    }

    #[test]
    fn a_change_moves_what_is_below_it() {
        let text = Text::from("0\n1\n2\n3\n4\n5\n6\n7\n8\n");
        let after = |range, new: &str| {
            let mut differences = differences();
            let change = Change::new(vec![Edit::new(range, new)]).unwrap();
            differences.follow(&text, &change);
            lines(&differences)
        };
        assert_eq!(after(0..0, "a"), [(1, 3), (5, 6), (8, 8)]);
        assert_eq!(after(0..0, "\n\n"), [(3, 5), (7, 8), (10, 10)]);
        assert_eq!(after(3..3, "\n"), [(1, 4), (6, 7), (9, 9)]);
        assert_eq!(after(2..6, ""), [(3, 4), (6, 6)]);
        assert_eq!(after(18..18, "\n"), [(1, 3), (5, 6), (8, 8)]);
    }
}
