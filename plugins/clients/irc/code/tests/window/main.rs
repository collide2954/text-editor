//! Tests of the plugin in a real window, with a fake host that has the servers.
#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod chats;
mod irc;
mod networks;
mod robust;
#[path = "../../../../../../crates/text-editor-window/tests/session/mod.rs"]
mod session;
