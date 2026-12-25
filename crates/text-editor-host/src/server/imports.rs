//! The action of a language server that corrects the imports of a file.

use serde_json::{Value, json};

/// What servers call this kind of action.
const KIND: &str = "source.organizeImports";

/// What the client can take. Without it, a server does not tell which actions it has.
pub fn support() -> Value {
    json!({ "codeActionLiteralSupport": { "codeActionKind": { "valueSet": [KIND] } } })
}

/// Whether a server with these abilities corrects imports.
pub fn has(capabilities: &Value) -> bool {
    let kinds = capabilities["codeActionProvider"]["codeActionKinds"].as_array();
    kinds.is_some_and(|kinds| kinds.iter().any(|kind| kind == KIND))
}

/// Asks for this action only, and for no problem in particular.
pub fn context() -> Value {
    json!({ "diagnostics": [], "only": [KIND] })
}

/// The edits in the answer of a server.
pub fn edits(result: &Value) -> Option<&Value> {
    let mut actions = result.as_array()?.iter();
    let action = actions.find(|action| action["kind"] == KIND)?;
    Some(&action["edit"]).filter(|edit| edit.is_object())
}
