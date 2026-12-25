//! LSP signature help, which is the signature of the called function with its current parameter.

use serde_json::{Value, json};
use text_editor_protocol::Signature;

/// Returns the client capabilities for signature help. Without `labelOffsetSupport`, a server names
/// each parameter by a part of the signature, which does not depend on the position encoding.
pub fn support() -> Value {
    json!({ "signatureInformation": { "activeParameterSupport": true } })
}

/// Returns the current signature in a response, or `None` if the position is not in a call.
pub fn read(result: &Value) -> Option<Signature> {
    let index = |value: &Value| usize::try_from(value.as_u64().unwrap_or(0)).ok();
    let signatures = result["signatures"].as_array()?;
    let current = index(&result["activeSignature"]).and_then(|index| signatures.get(index));
    let signature = current.or(signatures.first())?;
    let label = signature["label"].as_str()?;
    let parameter = signature.get("activeParameter").unwrap_or(&result["activeParameter"]);
    let parameter = index(parameter).and_then(|index| find(label, &signature["parameters"], index));
    let count = |end: usize| label[..end].chars().count();
    let parameter = parameter.map_or(0..0, |range| count(range.start)..count(range.end));
    let label = label.replace(|character: char| character.is_whitespace(), " ");
    Some(Signature { label, parameter })
}

/// Returns the byte range of a parameter in its signature. The parameters are found in their order,
/// because the name of the function can contain the name of a parameter.
fn find(label: &str, parameters: &Value, index: usize) -> Option<std::ops::Range<usize>> {
    let parameters = parameters.as_array()?;
    parameters.get(index)?;
    let start = label.find(['(', '<', '{', '[']).map_or(0, |bracket| bracket + 1);
    let mut range = start..start;
    for parameter in &parameters[..=index] {
        let name = parameter["label"].as_str()?;
        let start = range.end + label[range.end..].find(name)?;
        range = start..start + name.len();
    }
    Some(range)
}
