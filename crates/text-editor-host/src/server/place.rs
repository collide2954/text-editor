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
