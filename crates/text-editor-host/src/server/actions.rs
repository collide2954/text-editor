//! LSP code actions, which are the fixes and the refactorings for a range of a file.

use serde_json::{Value, json};
use text_editor_protocol::ActionKind;

use super::imports;

/// The kinds of code actions, by the start of their LSP name. The first match counts.
const KINDS: [(&str, ActionKind); 6] = [
    ("quickfix", ActionKind::Fix),
    ("refactor.extract", ActionKind::Extract),
    ("refactor.inline", ActionKind::Inline),
    ("refactor.rewrite", ActionKind::Rewrite),
    ("refactor", ActionKind::Refactor),
    ("source", ActionKind::Source),
];

/// Returns the client capabilities for code actions. Without them, a server does not list the kinds
/// that it supports, and it computes the edits of every action in advance.
pub fn support() -> Value {
    let kinds = KINDS.iter().map(|(name, _)| *name).chain([imports::KIND]).collect::<Vec<_>>();
    json!({
        "codeActionLiteralSupport": { "codeActionKind": { "valueSet": kinds } },
        "isPreferredSupport": true,
        "dataSupport": true,
        "resolveSupport": { "properties": ["edit"] },
    })
}

/// Whether the server can add the edits of a code action later.
pub fn can_resolve(capabilities: &Value) -> bool {
    capabilities["codeActionProvider"]["resolveProvider"] == true
}

/// Returns the title, the kind and the LSP item of each code action in a response, with the fixes
/// first. An action is left out if it only runs a command of the server, because the client does not
/// support that.
pub fn read(result: &Value, can_resolve: bool) -> Vec<(String, ActionKind, Value)> {
    let items = result.as_array().into_iter().flatten();
    let action = |item: &Value| {
        let has_edits = item["edit"].is_object();
        let is_later = can_resolve && (!item["data"].is_null() || item["command"].is_null());
        let is_usable = item["disabled"].is_null() && (has_edits || is_later);
        let title = item["title"].as_str()?.lines().next()?.to_owned();
        let name = item["kind"].as_str().unwrap_or_default();
        let kind = KINDS.iter().find(|(start, _)| name.starts_with(start));
        let kind = kind.map_or(ActionKind::Refactor, |(_, kind)| *kind);
        is_usable.then(|| (title, kind, item.clone()))
    };
    let mut actions: Vec<_> = items.filter_map(action).collect();
    actions.sort_by_key(|(_, kind, item)| (*kind, item["isPreferred"] != true));
    actions
}
