//! The soft wrapping of long lines. A wrapped line has several rows on the screen, but the text does
//! not change.

use std::ops::Range;
use std::sync::Arc;

use text_editor_text::{Change, Edit, Text};

use crate::screen::with_cells;

/// The width of a view that never scrolls sideways, although a row can be wider than the window.
pub const UNLIMITED: usize = usize::MAX / 2;

/// The rule by which the lines of a document are wrapped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Wrap {
    /// The number of cells in a row, without the spaces after its last word.
    pub room: usize,
    /// Whether a word is split only if it is longer than a row.
    pub by_words: bool,
    /// The first line that is wrapped. The ones above it have one row each.
    pub first: usize,
}

impl Wrap {
    /// Creates the rule for a pane with this width in cells. The last cell of a row is free, for the
    /// cursor at the end of the row.
    pub const fn words(cells: usize) -> Self {
        Self { room: cells.saturating_sub(1), by_words: true, first: 0 }
    }

    /// Returns the columns where the rows of a line start, except the first one.
    pub const fn starts(self, line: &str) -> Starts<'_> {
        Starts { rest: line, column: 0, wrap: self }
    }

    /// Returns the number of rows of a line after its first one.
    fn more(self, line: &str) -> usize {
        // A character other than a tab does not have more cells than bytes.
        let has_tab = || line.as_bytes().contains(&b'\t');
        if line.len() <= self.room && !has_tab() { 0 } else { self.starts(line).count() }
    }

    /// Returns the length of the first row in bytes and in characters, or `None` if the whole text
    /// fits into it.
    fn first_row(self, text: &str) -> Option<(usize, usize)> {
        let room = self.room.max(1);
        // Most rows have only characters with one byte and one cell.
        let bytes = text.as_bytes();
        let row = bytes.get(..room).unwrap_or(bytes);
        let next = bytes.get(room).copied();
        if !row.is_ascii() || row.contains(&b'\t') || next.is_some_and(|next| !next.is_ascii()) {
            return self.first_row_of_any(text, room);
        }
        let next = next?;
        let length = if !self.by_words {
            room
        } else if matches!(next, b' ' | b'\t') {
            let is_space = |byte: &u8| matches!(byte, b' ' | b'\t');
            room + bytes[room..].iter().position(|byte| !is_space(byte))?
        } else {
            row.iter().rposition(|byte| *byte == b' ').map_or(room, |space| space + 1)
        };
        Some((length, length))
    }

    /// Does the same for a row with any characters.
    fn first_row_of_any(self, text: &str, room: usize) -> Option<(usize, usize)> {
        // The first byte after a character, and the start of the last word.
        let (mut next, mut word) = (0, (0, 0));
        for (column, (character, cells)) in with_cells(text, 0).enumerate() {
            let byte = next;
            next += character.len_utf8();
            if self.by_words && matches!(character, ' ' | '\t') {
                word = (next, column + 1);
            } else if cells.end > room && cells.start > 0 {
                return Some(if word.1 > 0 { word } else { (byte, column) });
            }
        }
        None
    }
}

/// The columns where the rows of a line start.
#[derive(Clone, Debug)]
pub struct Starts<'a> {
    rest: &'a str,
    column: usize,
    wrap: Wrap,
}

impl Iterator for Starts<'_> {
    type Item = usize;

    fn next(&mut self) -> Option<usize> {
        let (bytes, columns) = self.wrap.first_row(self.rest)?;
        self.rest = &self.rest[bytes..];
        self.column += columns;
        Some(self.column)
    }
}

/// A line with more than one row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Long {
    line: usize,
    /// The number of its rows after the first one.
    more: usize,
    /// The sum of `more` for the long lines above it.
    above: usize,
}

/// The rows of the lines of a document, without its content. An edit counts only the rows of the
/// edited lines again.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Rows {
    /// The wrapped lines, or `None` if each line has one row.
    wrapped: Option<Arc<Wrapped>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Wrapped {
    wrap: Wrap,
    /// The lines with more than one row, in the order of the text.
    long: Vec<Long>,
}

fn push(long: &mut Vec<Long>, line: usize, more: usize) {
    if more > 0 {
        let above = long.last().map_or(0, |last| last.above + last.more);
        long.push(Long { line, more, above });
    }
}

/// The lines that an edit touches, before and after it.
struct Edited {
    old: Range<usize>,
    new: Range<usize>,
}

/// Returns the lines that a change of `text` touches. Edits in the same line are together.
fn edited_lines(change: &Change, text: &Text) -> Vec<Edited> {
    let mut all: Vec<Edited> = Vec::new();
    // The numbers of lines that the edits so far have added and removed.
    let (mut added, mut removed) = (0, 0);
    for Edit { range, text: inserted } in change.edits() {
        let [first, last] = [range.start, range.end].map(|position| text.place(position).line);
        let start = first + added - removed;
        added += inserted.matches('\n').count();
        removed += last - first;
        let end = last + 1 + added - removed;
        match all.last_mut() {
            Some(edited) if edited.old.end > first => {
                (edited.old.end, edited.new.end) = (last + 1, end);
            }
            _ => all.push(Edited { old: first..last + 1, new: start..end }),
        }
    }
    all
}

impl Rows {
    pub fn new(wrap: Option<Wrap>, text: &Text) -> Self {
        let wrapped = wrap.map(|wrap| {
            let mut long = Vec::new();
            for (line, content) in (wrap.first..).zip(text.lines_from(wrap.first)) {
                push(&mut long, line, wrap.more(&content));
            }
            Arc::new(Wrapped { wrap, long })
        });
        Self { wrapped }
    }

    pub fn wrap(&self) -> Option<Wrap> {
        self.wrapped.as_ref().map(|wrapped| wrapped.wrap)
    }

    fn long(&self) -> &[Long] {
        self.wrapped.as_ref().map_or(&[], |wrapped| &wrapped.long)
    }

    /// Counts the rows of the lines again that a change from `old` to `new` has touched.
    pub fn follow(&mut self, change: &Change, old: &Text, new: &Text) {
        let Some(wrap) = self.wrap() else { return };
        let more = |line| {
            let content = || new.line(line).unwrap_or_default();
            if line < wrap.first { 0 } else { wrap.more(&content()) }
        };
        let edited = edited_lines(change, old);
        let counts: Vec<Vec<usize>> =
            edited.iter().map(|edited| edited.new.clone().map(more).collect()).collect();
        // Most keys do not add a row, and then nothing changes for the other lines.
        if edited.iter().zip(&counts).all(|(edited, counts)| {
            let old = edited.old.clone().map(|line| self.count(line) - 1);
            edited.old == edited.new && old.eq(counts.iter().copied())
        }) {
            return;
        }
        let mut long = Vec::with_capacity(self.long().len() + edited.len());
        let mut kept = self.long().iter().peekable();
        // The end of the last edited lines in `old` and in `new`.
        let (mut from, mut to) = (0, 0);
        for (Edited { old, new }, counts) in edited.into_iter().zip(counts) {
            while let Some(kept) = kept.next_if(|kept| kept.line < old.start) {
                push(&mut long, kept.line - from + to, kept.more);
            }
            while kept.next_if(|kept| kept.line < old.end).is_some() {}
            (from, to) = (old.end, new.end);
            for (line, more) in new.zip(counts) {
                push(&mut long, line, more);
            }
        }
        for kept in kept {
            push(&mut long, kept.line - from + to, kept.more);
        }
        self.wrapped = Some(Arc::new(Wrapped { wrap, long }));
    }

    /// Returns the first row of a line, counted from 0 at the first line. For the number of lines, this
    /// is the number of all rows.
    pub fn row(&self, line: usize) -> usize {
        let long = self.long();
        let before = long.partition_point(|long| long.line < line);
        let last = before.checked_sub(1).and_then(|index| long.get(index));
        line + last.map_or(0, |last| last.above + last.more)
    }

    /// Returns the line of a row, and the number of rows of the same line above it.
    pub fn line(&self, row: usize) -> (usize, usize) {
        let long = self.long();
        let before = long.partition_point(|long| long.line + long.above <= row);
        let Some(last) = before.checked_sub(1).and_then(|index| long.get(index)) else {
            return (row, 0);
        };
        let inside = row - last.line - last.above;
        if inside <= last.more { (last.line, inside) } else { (row - last.above - last.more, 0) }
    }

    /// Returns the number of rows of a line.
    pub fn count(&self, line: usize) -> usize {
        self.row(line + 1) - self.row(line)
    }

    /// Returns the columns where the rows of a line start, except the first one.
    pub fn starts(&self, text: &Text, line: usize) -> Vec<usize> {
        match self.wrap().filter(|_| self.count(line) > 1) {
            Some(wrap) => wrap.starts(&text.line(line).unwrap_or_default()).collect(),
            None => Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    const NONE: [usize; 0] = [];

    fn starts(line: &str, room: usize, by_words: bool) -> Vec<usize> {
        Wrap { room, by_words, first: 0 }.starts(line).collect()
    }

    #[test]
    fn a_row_ends_after_the_spaces_of_its_last_word() {
        assert_eq!(starts("one two three", 5, true), [4, 8]);
        assert_eq!(starts("one two three", 7, true), [8]);
        assert_eq!(starts("one two      three", 7, true), [13]);
        assert_eq!(starts("one two      ", 7, true), NONE);
        assert_eq!(starts("one two three", 5, false), [5, 10]);
        assert_eq!(starts("", 5, true), NONE);
        assert_eq!(starts("ab", 0, true), [1]);
    }

    #[test]
    fn only_a_word_that_is_longer_than_a_row_is_split() {
        assert_eq!(starts("a abcdefgh b", 4, true), [2, 6, 11]);
        assert_eq!(starts("a abcdefghi b", 4, true), [2, 6, 10]);
        assert_eq!(starts("日本語 日本", 4, true), [2, 4]);
        assert_eq!(starts("日本", 1, true), [1]);
        // An accent stays with its letter, also after a row of simple letters.
        assert_eq!(starts("abe\u{301}cd", 3, false), [4]);
        // All characters of an emoji stay together.
        assert_eq!(starts("ab\u{1f469}\u{200d}\u{1f680}cd", 3, false), [2, 6]);
    }

    /// Finds the rows one character after the other.
    fn slowly(line: &str, room: usize, by_words: bool) -> Vec<usize> {
        let mut starts = Vec::new();
        let (mut start, mut rest) = (0, line);
        let count = |text: &str| text.chars().count();
        while let Some(at) = with_cells(rest, 0).position(|(character, cells)| {
            let is_space = by_words && matches!(character, ' ' | '\t');
            !is_space && cells.start > 0 && cells.end > room
        }) {
            let byte = rest.char_indices().nth(at).map_or(0, |(byte, _)| byte);
            let space = rest[..byte].rfind([' ', '\t']).filter(|_| by_words);
            let (_, next) = rest.split_at(space.map_or(byte, |space| space + 1));
            start += count(rest) - count(next);
            starts.push(start);
            rest = next;
        }
        starts
    }

    /// Lines of short and long words with some characters that do not have one cell.
    fn text() -> impl Strategy<Value = String> {
        "([a-c]{1,9}| |  |\t|日本|\u{e9}|e\u{301}|\u{1f469}\u{1f3fd}\u{200d}\u{1f680}|1\u{fe0f}\u{20e3}|\n){0,60}"
    }

    proptest! {
        #[test]
        fn the_fast_way_finds_the_same_rows(line in text(), room in 1..12_usize, by_words: bool) {
            let line = line.replace('\n', "");
            let wrap = Wrap { room, by_words, first: 0 };
            let expected = slowly(&line, room, by_words);
            prop_assert_eq!(wrap.starts(&line).collect::<Vec<_>>(), &expected[..]);
            prop_assert_eq!(wrap.more(&line), expected.len());
        }

        #[test]
        fn a_row_and_its_line_belong_together(text in text(), room in 1..12_usize) {
            let text = Text::from(text.as_str());
            let rows = Rows::new(Some(Wrap::words(room)), &text);
            let mut row = 0;
            for line in 0..text.line_count() {
                prop_assert_eq!(rows.row(line), row);
                for index in 0..=rows.starts(&text, line).len() {
                    prop_assert_eq!(rows.line(row), (line, index));
                    row += 1;
                }
            }
            prop_assert_eq!(rows.row(text.line_count()), row);
        }

        #[test]
        fn an_edit_counts_the_same_rows_as_a_new_start(
            text in text(),
            mut places in prop::collection::vec(0..200_usize, 0..8),
            words in prop::collection::vec("[ab \n]{0,9}", 4),
            room in 1..12_usize,
        ) {
            let old = Text::from(text.as_str());
            for place in &mut places {
                *place = (*place).min(old.len());
            }
            places.sort_unstable();
            let edits = places.as_chunks::<2>().0.iter().zip(&words);
            let edits = edits.map(|(ends, word)| Edit::new(ends[0]..ends[1], word.as_str()));
            let change = Change::new(edits.collect()).unwrap();
            let mut new = old.clone();
            change.apply(&mut new).unwrap();
            let mut rows = Rows::new(Some(Wrap::words(room)), &old);
            rows.follow(&change, &old, &new);
            prop_assert_eq!(rows, Rows::new(Some(Wrap::words(room)), &new));
        }
    }
}
