use std::borrow::Cow;
use std::fmt;
use std::ops::Range;

use ropey::Rope;
use serde::{Deserialize, Serialize};
use unicode_segmentation::{GraphemeCursor, UnicodeSegmentation};

use crate::movement::Script;

/// A zero-based line and column.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Place {
    pub line: usize,
    pub column: usize,
}

/// A text buffer. A position is the number of `char` values before it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Text {
    rope: Rope,
}

impl From<&str> for Text {
    fn from(text: &str) -> Self {
        Self { rope: Rope::from_str(text) }
    }
}

impl fmt::Display for Text {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.rope.chunks().try_for_each(|chunk| f.write_str(chunk))
    }
}

impl Text {
    pub fn len(&self) -> usize {
        self.rope.len_chars()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Whether both are copies of the same version. This does not compare the content, so it can
    /// return `false` for equal content.
    pub fn is_same_version(&self, other: &Self) -> bool {
        self.rope.is_instance(&other.rope)
    }

    pub fn line_count(&self) -> usize {
        self.rope.len_lines()
    }

    pub fn line(&self, line: usize) -> Option<String> {
        let mut text = String::from(self.rope.get_line(line)?);
        if text.ends_with('\n') {
            text.pop();
        }
        Some(text)
    }

    /// Returns the lines from a line on, without their line breaks.
    pub fn lines_from(&self, line: usize) -> impl Iterator<Item = Cow<'_, str>> {
        let lines = self.rope.lines_at(line.min(self.line_count()));
        lines.map(|line| match Cow::from(line) {
            Cow::Borrowed(line) => Cow::Borrowed(line.strip_suffix('\n').unwrap_or(line)),
            Cow::Owned(line) => {
                Cow::Owned(line.strip_suffix('\n').map(ToOwned::to_owned).unwrap_or(line))
            }
        })
    }

    pub fn slice(&self, range: Range<usize>) -> String {
        self.rope.slice(range).into()
    }

    pub(crate) fn replace(&mut self, range: Range<usize>, text: &str) {
        let start = range.start;
        self.rope.remove(range);
        self.rope.insert(start, text);
    }

    /// Replaces several ranges at once. They must be in ascending order, without overlaps.
    pub(crate) fn replace_all<'a>(
        &mut self,
        parts: impl Iterator<Item = (&'a Range<usize>, &'a str)>,
    ) {
        let old = self.to_string();
        let mut new = String::with_capacity(old.len());
        let mut kept = 0;
        for (range, text) in parts {
            new.push_str(&old[kept..self.byte(range.start)]);
            new.push_str(text);
            kept = self.byte(range.end);
        }
        new.push_str(&old[kept..]);
        *self = Self::from(new.as_str());
    }

    /// Converts a position to a byte offset in UTF-8.
    pub fn byte(&self, position: usize) -> usize {
        self.rope.char_to_byte(position.min(self.len()))
    }

    pub fn line_start(&self, line: usize) -> usize {
        self.rope.line_to_char(line.min(self.line_count()))
    }

    pub fn line_end(&self, line: usize) -> usize {
        if line + 1 < self.line_count() { self.line_start(line + 1) - 1 } else { self.len() }
    }

    pub fn place(&self, position: usize) -> Place {
        let position = position.min(self.len());
        let line = self.rope.char_to_line(position);
        Place { line, column: position - self.line_start(line) }
    }

    pub fn position(&self, place: Place) -> usize {
        if place.line >= self.line_count() {
            return self.len();
        }
        self.line_start(place.line).saturating_add(place.column).min(self.line_end(place.line))
    }

    pub fn place_utf16(&self, position: usize) -> Place {
        let position = position.min(self.len());
        let line = self.place(position).line;
        let start = self.rope.char_to_utf16_cu(self.line_start(line));
        Place { line, column: self.rope.char_to_utf16_cu(position) - start }
    }

    pub fn position_utf16(&self, place: Place) -> usize {
        if place.line >= self.line_count() {
            return self.len();
        }
        let start = self.rope.char_to_utf16_cu(self.line_start(place.line));
        let end = self.rope.char_to_utf16_cu(self.line_end(place.line));
        self.rope.utf16_cu_to_char(start.saturating_add(place.column).min(end))
    }

    pub fn next_character(&self, position: usize) -> usize {
        let place = self.place(position);
        if position >= self.line_end(place.line) {
            return (position + 1).min(self.len());
        }
        let rest = self.slice(position..self.line_end(place.line));
        position + rest.graphemes(true).next().map_or(0, |character| character.chars().count())
    }

    pub fn previous_character(&self, position: usize) -> usize {
        let start = self.line_start(self.place(position).line);
        if position == start {
            return position.saturating_sub(1);
        }
        let before = self.slice(start..position);
        position
            - before.graphemes(true).next_back().map_or(0, |character| character.chars().count())
    }

    /// Returns the index of the grapheme cluster at a position in its line. An emoji of several
    /// characters is one cluster.
    pub fn cluster(&self, position: usize) -> usize {
        let Place { line, column } = self.place(position);
        let (start, end) = (self.line_start(line), self.line_end(line));
        if self.is_ascii(start..end) {
            return column;
        }
        let mut before = 0;
        let content = self.slice(start..end);
        let ends = content.graphemes(true).map(|cluster| {
            before += cluster.chars().count();
            before
        });
        ends.take_while(|end| *end <= column).count()
    }

    /// Returns the start of a grapheme cluster by its index in a line, or the end of a shorter line.
    pub fn cluster_start(&self, line: usize, cluster: usize) -> usize {
        let (start, end) = (self.line_start(line), self.line_end(line));
        if self.is_ascii(start..end) {
            return start.saturating_add(cluster).min(end);
        }
        let content = self.slice(start..end);
        let before = content.graphemes(true).take(cluster);
        start + before.map(|cluster| cluster.chars().count()).sum::<usize>()
    }

    /// Whether each character of a range has one byte.
    fn is_ascii(&self, range: Range<usize>) -> bool {
        self.byte(range.end) - self.byte(range.start) == range.end - range.start
    }

    /// Returns the start of the grapheme cluster at a position.
    pub fn character_start(&self, position: usize) -> usize {
        let line = self.place(position).line;
        let (start, end) = (self.line_start(line), self.line_end(line));
        if self.is_ascii(start..end) {
            return position;
        }
        let content = self.slice(start..end);
        let at = self.byte(position) - self.byte(start);
        // The cursor reads only the characters around it, because a line can be long.
        let mut cursor = GraphemeCursor::new(at, content.len(), true);
        if cursor.is_boundary(&content, 0) != Ok(false) {
            return position;
        }
        let first = cursor.prev_boundary(&content, 0).ok().flatten().unwrap_or(0);
        position - content[first..at].chars().count()
    }

    pub fn next_word(&self, position: usize) -> usize {
        let position = position.min(self.len());
        let line = self.place(position).line;
        let first = self.slice(position..self.line_start(line + 1));
        let others = (line + 1..self.line_count()).map(|line| self.whole_line(line));
        let parts = std::iter::once(first).chain(others).flat_map(|line| parts(&line));
        position + word_length(parts, Script::continues)
    }

    pub fn previous_word(&self, position: usize) -> usize {
        let position = position.min(self.len());
        let line = self.place(position).line;
        let first = self.slice(self.line_start(line)..position);
        let others = (0..line).rev().map(|line| self.whole_line(line));
        let parts =
            std::iter::once(first).chain(others).flat_map(|line| parts(&line).into_iter().rev());
        position - word_length(parts, |last, own| own.continues(last))
    }

    /// Returns the characters before a position, with the last one first.
    pub(crate) fn characters_before(&self, position: usize) -> impl Iterator<Item = char> + '_ {
        self.rope.chars_at(position).reversed()
    }

    pub(crate) fn characters_after(&self, position: usize) -> impl Iterator<Item = char> + '_ {
        self.rope.chars_at(position)
    }

    fn whole_line(&self, line: usize) -> String {
        self.slice(self.line_start(line)..self.line_start(line + 1))
    }

    /// Returns the first position in a line that is not whitespace.
    pub fn first_letter(&self, line: usize) -> usize {
        let text = self.line(line).unwrap_or_default();
        self.line_start(line) + text.chars().take_while(|c| c.is_whitespace()).count()
    }

    pub(crate) fn is_blank(&self, line: usize) -> bool {
        self.first_letter(line) == self.line_end(line)
    }
}

/// Returns the number of `char` values in each grapheme cluster, and its script if it is in a word.
fn parts(line: &str) -> Vec<(usize, Option<Script>)> {
    let parts = line.graphemes(true);
    parts.map(|part| (part.chars().count(), part.chars().find_map(Script::of))).collect()
}

/// Returns the number of `char` values up to the end of the first word. `continues` compares the script of
/// a part with that of the next one.
fn word_length(
    parts: impl Iterator<Item = (usize, Option<Script>)>,
    continues: impl Fn(Script, Script) -> bool,
) -> usize {
    let mut last = None;
    let word = parts.take_while(|&(_, own)| {
        let is_same = last.is_none_or(|last| own.is_some_and(|own| continues(last, own)));
        last = own.or(last);
        is_same
    });
    word.map(|(length, _)| length).sum()
}
