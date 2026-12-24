//! Positions as language servers write them, with a line and a column.

use std::ops::Range;

use serde_json::{Value, json};
use text_editor_text::{Place, Text};

/// What a server counts in a line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unit {
    Character,
    Utf16,
}

impl Unit {
    pub fn write(self, text: &Text, position: usize) -> Value {
        let place = match self {
            Self::Character => text.place(position),
            Self::Utf16 => text.place_utf16(position),
        };
        json!({ "line": place.line, "character": place.column })
    }

    pub fn read(self, text: &Text, value: &Value) -> Option<usize> {
        let number = |name| value[name].as_u64().and_then(|value| usize::try_from(value).ok());
        let place = Place { line: number("line")?, column: number("character")? };
        Some(match self {
            Self::Character => text.position(place),
            Self::Utf16 => text.position_utf16(place),
        })
    }

    pub fn range(self, text: &Text, value: &Value) -> Option<Range<usize>> {
        Some(self.read(text, &value["start"])?..self.read(text, &value["end"])?)
    }
}

/// The name around a position.
pub fn name(text: &Text, position: usize) -> Range<usize> {
    let position = position.min(text.len());
    let line = text.place(position).line;
    let before = text.slice(text.line_start(line)..position);
    let after = text.slice(position..text.line_end(line));
    let is_word = |c: &char| c.is_alphanumeric() || *c == '_';
    let start = position - before.chars().rev().take_while(is_word).count();
    start..position + after.chars().take_while(is_word).count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_around_its_position() {
        let text = Text::from(
            "é.größe_1()
x",
        );
        assert_eq!([2, 5, 9].map(|position| name(&text, position)), [2..9, 2..9, 2..9]);
        assert_eq!([1, 11, 99].map(|position| name(&text, position)), [0..1, 11..11, 12..13]);
    }
}
