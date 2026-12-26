//! LSP symbols, which are the functions, types and other named parts of a file or a project.

use std::io::Write;
use std::path::Path;

use serde_json::{Value, json};
use text_editor_protocol::{Event, Spot, Symbol};
use text_editor_text::Text;

use super::place::Unit;
use super::{Client, Files};

/// The words for the kinds of symbols, in the order of their LSP numbers from 1. The empty ones are
/// for the values of data formats. `rust-analyzer` also uses one of them for `impl` blocks.
const KINDS: [&str; 26] = [
    "file",
    "module",
    "namespace",
    "package",
    "class",
    "method",
    "property",
    "field",
    "constructor",
    "enum",
    "interface",
    "function",
    "variable",
    "constant",
    "",
    "",
    "",
    "",
    "",
    "",
    "",
    "variant",
    "struct",
    "event",
    "operator",
    "type",
];

/// Maximum number of symbols in the response to a search. The host reads the file of each one.
const LIMIT: usize = 100;

/// Returns the parameters of a search in the project. By default, `rust-analyzer` finds only types,
/// and the last two parameters are its extension for all symbols. Other servers ignore them.
pub fn search(query: &str) -> Value {
    json!({ "query": query, "searchScope": "workspace", "searchKind": "allSymbols" })
}

/// Converts the symbols of a file. A server returns them as a tree or as a list.
pub fn of_file(result: &Value, path: &Path, text: &Text, unit: Unit) -> Vec<Symbol> {
    let mut symbols = Vec::new();
    let mut waiting: Vec<_> =
        result.as_array().into_iter().flatten().map(|item| (item, "")).collect();
    while let Some((item, parent)) = waiting.pop() {
        let name = item["name"].as_str().unwrap_or_default();
        let children = item["children"].as_array().into_iter().flatten();
        waiting.extend(children.map(|child| (child, name)));
        let range = match &item["selectionRange"] {
            Value::Null => &item["location"]["range"],
            range => range,
        };
        let Some(position) = unit.read(text, &range["start"]) else { continue };
        let spot = Spot { path: path.to_string_lossy().into_owned(), position };
        symbols.push(symbol(item, parent, spot, text.place(position).line));
    }
    symbols.sort_by_key(|symbol| symbol.spot.position);
    symbols
}

/// Converts an LSP symbol. In a list, it has the name of its parent itself.
fn symbol(item: &Value, parent: &str, spot: Spot, line: usize) -> Symbol {
    let text = |name: &str| item[name].as_str().unwrap_or_default().to_owned();
    let kind = item["kind"].as_u64().and_then(|kind| usize::try_from(kind).ok()?.checked_sub(1));
    let kind = kind.and_then(|kind| KINDS.get(kind)).copied().unwrap_or_default();
    let container = if parent.is_empty() { text("containerName") } else { parent.to_owned() };
    Symbol { name: text("name"), kind: kind.into(), container, spot, line }
}

/// Returns how well a name matches a query, where 0 is best.
fn rank(name: &str, query: &str) -> usize {
    let (name, query) = (name.to_lowercase(), query.trim().to_lowercase());
    [name == query, name.starts_with(&query), name.contains(&query), true]
        .iter()
        .take_while(|fits| !**fits)
        .count()
}

impl<Input: Write, Tell: Fn(Event)> Client<'_, Input, Tell> {
    /// Converts the results of a search, with the best match first. A symbol without a valid
    /// position is left out, for example if its file no longer exists.
    pub(super) fn matches(&self, result: &Value, query: &str) -> Vec<Symbol> {
        let mut items: Vec<_> = result.as_array().into_iter().flatten().collect();
        items.sort_by_cached_key(|item| rank(item["name"].as_str().unwrap_or_default(), query));
        let mut files = Files::new();
        let found = items.into_iter().take(LIMIT).filter_map(|item| {
            let place = self.place(&mut files, &item["location"]).ok()??;
            Some(symbol(item, "", place.spot, place.line))
        });
        found.collect()
    }
}
