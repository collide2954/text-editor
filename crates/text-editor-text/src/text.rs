use std::fmt;
use std::ops::Range;

use ropey::Rope;
use unicode_segmentation::UnicodeSegmentation;

/// A line and a column, both counted from zero.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place {
    pub line: usize,
    pub column: usize,
}

/// A text in which each position counts characters from the start.
#[derive(Clone, Debug, Default)]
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

    pub fn slice(&self, range: Range<usize>) -> String {
        self.rope.slice(range).into()
    }

    pub(crate) fn replace(&mut self, range: Range<usize>, text: &str) {
        let start = range.start;
        self.rope.remove(range);
        self.rope.insert(start, text);
    }

    /// Replaces parts that are in their order, all at once.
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

    /// The number of UTF-8 bytes before a position.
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

    /// The start of what a reader sees as one character, if the position is inside of one.
    pub(crate) fn character_start(&self, position: usize) -> usize {
        let line = self.place(position).line;
        let mut start = self.line_start(line);
        for character in self.slice(start..self.line_end(line)).graphemes(true) {
            let end = start + character.chars().count();
            if end > position {
                return start;
            }
            start = end;
        }
        position
    }

    pub fn next_word(&self, position: usize) -> usize {
        let characters = self.rope.chars_at(position.min(self.len()));
        position + word_length(characters)
    }

    pub fn previous_word(&self, position: usize) -> usize {
        let characters = self.rope.chars_at(position.min(self.len())).reversed();
        position - word_length(characters)
    }

    pub(crate) fn first_letter(&self, line: usize) -> usize {
        let text = self.line(line).unwrap_or_default();
        self.line_start(line) + text.chars().take_while(|c| c.is_whitespace()).count()
    }
}

fn word_length(characters: impl Iterator<Item = char>) -> usize {
    let mut inside = false;
    characters
        .take_while(|&c| {
            let word = c.is_alphanumeric() || c == '_';
            let goes_on = word || !inside;
            inside |= word;
            goes_on
        })
        .count()
}
