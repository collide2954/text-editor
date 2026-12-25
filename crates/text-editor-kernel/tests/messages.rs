use serde_json::{Value, json};
use text_editor_kernel::Signer;

/// A message as a kernel sends it, with a signature that Python made.
const STATUS: [&str; 7] = [
    "topic",
    "<IDS|MSG>",
    "a7ec764f3d49de343601be934f53708db315e27d6569bbd35faa0fc765d5eb65",
    r#"{"msg_id":"1","msg_type":"status"}"#,
    r#"{"msg_id":"0"}"#,
    "{}",
    r#"{"execution_state":"idle"}"#,
];

#[test]
fn a_message_of_a_kernel_is_read() {
    let message = Signer::new("a-key").read(&STATUS).unwrap();
    assert_eq!((message.kind.as_str(), message.id.as_str()), ("status", "1"));
    assert_eq!(message.parent.as_deref(), Some("0"));
    assert_eq!(message.content, json!({"execution_state": "idle"}));
}

#[test]
fn a_message_with_a_wrong_signature_is_refused() {
    assert!(Signer::new("another-key").read(&STATUS).is_err());
    let mut changed = STATUS;
    changed[6] = r#"{"execution_state":"busy"}"#;
    assert!(Signer::new("a-key").read(&changed).is_err());
    changed = STATUS;
    changed[2] = "";
    assert!(Signer::new("a-key").read(&changed).is_err());
}

#[test]
fn a_message_that_is_cut_is_refused() {
    for length in 0..STATUS.len() {
        assert!(Signer::new("a-key").read(&STATUS[..length]).is_err(), "{length}");
    }
}

#[test]
fn a_request_has_all_parts_of_the_protocol() {
    let signer = Signer::new("a-key");
    let (id, frames) = signer.request("execute_request", &json!({"code": "1"}));
    assert_eq!((frames.len(), &*frames[0]), (6, b"<IDS|MSG>".as_slice()));
    let header: Value = serde_json::from_slice(&frames[2]).unwrap();
    assert_eq!((&header["msg_id"], &header["msg_type"]), (&json!(id), &json!("execute_request")));
    assert_eq!(header["version"], "5.3");
    let date = header["date"].as_str().unwrap();
    assert!(date.starts_with("20") && date.ends_with('Z') && date.len() == 24, "{date}");
    let (other, _) = signer.request("execute_request", &json!({}));
    assert_ne!(id, other);
    // Another program with the same key can read it.
    let message = Signer::new("a-key").read(&frames).unwrap();
    assert_eq!((message.id, message.parent), (id, None));
}
