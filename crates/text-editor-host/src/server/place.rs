//! Conversion between LSP positions, with a line and a column, and character offsets.

use std::ops::Range;

use serde_json::{Value, json};
use text_editor_protocol::Problem;
use text_editor_text::{Change, Edit, Place, Text};

/// The position encoding of the server, which is the unit of its columns.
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

    /// Converts a list of LSP text edits. A missing list means that there are none.
    pub fn edits(self, text: &Text, list: &Value) -> Result<Vec<Edit>, Problem> {
        let edit = |edit: &Value| {
            let range = self.range(text, &edit["range"])?;
            Some(Edit::new(range, edit["newText"].as_str()?.replace("\r\n", "\n")))
        };
        let edits = list.as_array().into_iter().flatten().map(edit);
        edits.collect::<Option<_>>().ok_or(Problem::BadChange)
    }

    pub fn change(self, text: &Text, list: &Value) -> Result<Change, Problem> {
        Change::new(self.edits(text, list)?).map_err(|_| Problem::BadChange)
    }
}

/// Returns the change from the old to the new text, as one edit that covers all differences.
pub fn difference(old: &Text, new: &Text) -> Change {
    let [old, new] = [old, new].map(|text| text.to_string().chars().collect::<Vec<_>>());
    let start = old.iter().zip(&new).take_while(|(old, new)| old == new).count();
    let ends = old[start..].iter().rev().zip(new[start..].iter().rev());
    let same = ends.take_while(|(old, new)| old == new).count();
    let text = new[start..new.len() - same].iter().collect::<String>();
    Change::new(vec![Edit::new(start..old.len() - same, text)]).unwrap_or_default()
}

/// Returns the range of the name at a position, which is empty if there is none.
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
    fn edits_of_a_server_become_one_change() {
        let place = |line, character| json!({ "line": line, "character": character });
        let edit =
            |start, end, text| json!({ "range": { "start": start, "end": end }, "newText": text });
        let mut text = Text::from("🦀ab\nc");
        let edits = json!([
            edit(place(1, 0), place(9, 0), "x\r\n"),
            edit(place(0, 2), place(0, 2), "1"),
            edit(place(0, 2), place(0, 2), "2"),
        ]);
        Unit::Utf16.change(&text, &edits).unwrap().apply(&mut text).unwrap();
        assert_eq!(text.to_string(), "🦀12ab\nx\n");
        let nothing = Unit::Utf16.change(&text, &Value::Null);
        assert_eq!(nothing, Ok(Change::default()));
        let twice = json!([edit(place(0, 0), place(0, 3), ""), edit(place(0, 2), place(0, 4), "")]);
        assert_eq!(Unit::Utf16.change(&text, &twice), Err(Problem::BadChange));
        assert_eq!(Unit::Utf16.change(&text, &json!([{}])), Err(Problem::BadChange));
    }

    #[test]
    fn a_difference_leads_from_one_text_to_the_other() {
        let texts = ["", "a", "aa", "aba", "é🦀b", "éb", "xéby"];
        for (old, new) in texts.iter().flat_map(|old| texts.map(|new| (*old, new))) {
            let mut text = Text::from(old);
            let change = difference(&text, &Text::from(new));
            change.apply(&mut text).unwrap();
            assert_eq!((text.to_string().as_str(), change.is_empty()), (new, old == new));
        }
    }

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
