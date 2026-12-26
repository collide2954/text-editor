//! Conversion of LSP completion items to the completions in the window.

use serde_json::Value;
use text_editor_protocol::Entry;
use text_editor_text::Text;

use super::place::{self, Unit};
use super::snippet::{self, Snippet};

/// Maximum number of completions sent to the window. A longer list is not useful, because each
/// typed character requests a new one.
const MOST: usize = 200;
const SNIPPET: u64 = 2;
const AS_IT_IS: u64 = 1;

/// Returns the items of a completion result, which is a list or a `CompletionList` object.
pub fn items(result: &Value) -> Vec<&Value> {
    let items = result["items"].as_array().or(result.as_array());
    items.into_iter().flatten().collect()
}

/// Returns the completions that match the name before a position, each with its LSP item. The best
/// one is first.
pub fn entries(result: &Value, text: &Text, position: usize, unit: Unit) -> Vec<(Entry, Value)> {
    let position = position.min(text.len());
    let mut items = items(result);
    let order =
        |item: &Value| item["sortText"].as_str().or(item["label"].as_str()).map(str::to_owned);
    items.sort_by_cached_key(|item| (item["preselect"] != true, order(item)));
    let entries = items.into_iter().filter_map(|item| {
        let entry = entry(item, text, position, unit)?;
        let typed = text.slice(entry.range.start.min(position)..position);
        has_letters(&entry.filter, &typed).then(|| (entry, item.clone()))
    });
    entries.take(MOST).collect()
}

/// Whether two items from different lists are the same completion.
pub fn same(one: &Value, other: &Value) -> bool {
    ["label", "labelDetails", "kind", "filterText"].iter().all(|part| one[part] == other[part])
}

fn entry(item: &Value, text: &Text, position: usize, unit: Unit) -> Option<Entry> {
    let label = item["label"].as_str()?;
    let edit = &item["textEdit"];
    // An `InsertReplaceEdit` has the ranges `insert` and `replace` instead of `range`.
    let range = match (&edit["range"], &edit["insert"]) {
        (Value::Null, Value::Null) => place::name(text, position).start..position,
        (Value::Null, range) | (range, _) => unit.range(text, range)?,
    };
    if range.start > range.end {
        return None;
    }
    let new = edit["newText"].as_str().or(item["insertText"].as_str()).unwrap_or(label);
    let mut new = new.replace("\r\n", "\n");
    if item["insertTextMode"] != AS_IT_IS {
        new = new.replace('\n', &format!("\n{}", indentation(text, range.start)));
    }
    let Snippet { text, stops } = if item["insertTextFormat"] == SNIPPET {
        snippet::parse(&new)
    } else {
        let end = new.chars().count();
        Snippet { text: new, stops: std::iter::once(end..end).collect() }
    };
    let filter = item["filterText"].as_str().unwrap_or(label);
    let (label, filter) = (label.to_owned(), filter.to_owned());
    Some(Entry { label, detail: detail(item), filter, range, text, stops })
}

/// Returns the indentation of the line at a position. The other lines of a completion get the same
/// indentation.
fn indentation(text: &Text, position: usize) -> String {
    let start = text.line_start(text.place(position).line);
    text.slice(start..position).chars().take_while(|c| c.is_whitespace()).collect()
}

/// Returns the `labelDetails` of an item, such as its module, or else its `detail`, such as its
/// type.
fn detail(item: &Value) -> String {
    let details = &item["labelDetails"];
    let parts = [&details["detail"], &details["description"]];
    let parts = parts.into_iter().filter_map(Value::as_str).map(str::trim);
    let detail = parts.filter(|part| !part.is_empty()).collect::<Vec<_>>().join(" ");
    if detail.is_empty() { item["detail"].as_str().unwrap_or_default().to_owned() } else { detail }
}

/// Whether a name contains the typed characters in order, ignoring case. A stricter match, such as
/// a prefix match, never finds a name that this one misses.
fn has_letters(name: &str, typed: &str) -> bool {
    let mut letters = name.chars().flat_map(char::to_lowercase);
    typed.chars().flat_map(char::to_lowercase).all(|typed| letters.any(|letter| letter == typed))
}

#[cfg(test)]
mod tests {
    use std::ops::Range;

    use serde_json::json;

    use super::*;

    /// The entries at the end of a text.
    fn at_end(text: &str, result: &Value) -> Vec<Entry> {
        let text = Text::from(text);
        let entries = entries(result, &text, text.len(), Unit::Utf16);
        entries.into_iter().map(|(entry, _)| entry).collect()
    }

    fn range(start: usize, end: usize) -> Value {
        let place = |character| json!({ "line": 0, "character": character });
        json!({ "start": place(start), "end": place(end) })
    }

    fn labels(entries: &[Entry]) -> Vec<&str> {
        entries.iter().map(|entry| entry.label.as_str()).collect()
    }

    #[test]
    fn an_entry_can_say_what_it_replaces() {
        let cases: [(Value, Range<usize>, &str); 5] = [
            (json!({ "label": "abc" }), 2..4, "abc"),
            (json!({ "label": "x", "filterText": "ab", "insertText": "y" }), 2..4, "y"),
            (
                json!({ "label": "abc", "filterText": "🦀.abc", "textEdit": { "range": range(0, 5), "newText": "z" } }),
                0..4,
                "z",
            ),
            (
                json!({ "label": "abc", "textEdit":
                { "insert": range(3, 5), "replace": range(3, 9), "newText": "z" } }),
                2..4,
                "z",
            ),
            (json!({ "label": "abc", "insertText": "$1", "insertTextFormat": 1 }), 2..4, "$1"),
        ];
        for (item, range, new) in cases {
            let entries = at_end("🦀.ab", &json!([item]));
            let end = new.chars().count();
            let entry = &entries[0];
            assert_eq!((entry.range.clone(), entry.text.as_str()), (range, new));
            assert_eq!(entry.stops, std::slice::from_ref(&(end..end)));
        }
    }

    #[test]
    fn an_entry_shows_its_module_or_its_type() {
        let details = json!({ "detail": " (use a::B)", "description": "B" });
        let items = json!({ "isIncomplete": true, "items": [
            { "label": "a", "labelDetails": details, "detail": "no" },
            { "label": "b", "detail": "u8" },
            { "label": "c" },
        ] });
        let entries = at_end("", &items);
        let details: Vec<_> = entries.iter().map(|entry| entry.detail.as_str()).collect();
        assert_eq!(details, ["(use a::B) B", "u8", ""]);
    }

    #[test]
    fn a_snippet_goes_on_at_the_indentation_of_its_line() {
        let item =
            json!({ "label": "if", "insertText": "if $1 {\n    $0\n}", "insertTextFormat": 2 });
        let entry = &at_end("a;\n  i", &json!([item]))[0];
        assert_eq!(entry.text, "if  {\n      \n  }");
        assert_eq!(entry.stops, [3..3, 12..12]);
    }

    #[test]
    fn the_server_gives_the_order() {
        let items = json!([
            { "label": "b" },
            { "label": "c", "sortText": "a" },
            { "label": "d", "preselect": true },
            { "label": "a", "sortText": "c" },
        ]);
        assert_eq!(labels(&at_end("", &items)), ["d", "c", "b", "a"]);
    }

    #[test]
    fn a_long_list_keeps_the_entries_that_fit() {
        let label = |number: usize| json!({ "label": format!("Name{number:04}") });
        let items: Vec<_> = (0..1000).map(label).collect();
        let entries = at_end("NA9", &json!(items));
        assert_eq!(entries.len(), MOST);
        assert_eq!(labels(&entries[..2]), ["Name0009", "Name0019"]);
    }

    #[test]
    fn a_position_after_the_end_is_the_end() {
        let found = entries(&json!([{ "label": "ab" }]), &Text::from("a"), 100, Unit::Utf16);
        assert_eq!(found[0].0.range, 0..1);
    }

    #[test]
    fn a_list_can_be_missing_or_broken() {
        assert_eq!(at_end("a", &Value::Null), []);
        let edit = json!({ "range": range(1, 0), "newText": "" });
        assert_eq!(at_end("a", &json!([{}, { "label": "a", "textEdit": edit }])), []);
    }
}
