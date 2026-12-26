//! The LSP code action `source.organizeImports`, which corrects the imports of a file.

use serde_json::{Value, json};

const KIND: &str = "source.organizeImports";

/// Returns the client capabilities for code actions. Without them, a server does not list the kinds
/// that it supports.
pub fn support() -> Value {
    json!({ "codeActionLiteralSupport": { "codeActionKind": { "valueSet": [KIND] } } })
}

/// Whether the server capabilities include this code action.
pub fn has(capabilities: &Value) -> bool {
    let kinds = capabilities["codeActionProvider"]["codeActionKinds"].as_array();
    kinds.is_some_and(|kinds| kinds.iter().any(|kind| kind == KIND))
}

/// Returns the context of the request: only this kind of action, without diagnostics to fix.
pub fn context() -> Value {
    json!({ "diagnostics": [], "only": [KIND] })
}

/// Returns the `WorkspaceEdit` of the code action, if the result has one.
pub fn edits(result: &Value) -> Option<&Value> {
    let mut actions = result.as_array()?.iter();
    let action = actions.find(|action| action["kind"] == KIND)?;
    Some(&action["edit"]).filter(|edit| edit.is_object())
}
