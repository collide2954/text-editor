//! The IRC plugin. One half is a client without input or output. It receives bytes and the time, and
//! returns bytes and changes. The other half shows its chats in the editor, which has the connections.

mod backoff;
mod chat;
mod client;
mod file;
mod history;
mod interface;
mod line;
mod network;
mod outbox;
mod plugin;
mod server;
mod settings;
mod setup;
mod text;
mod time;

pub use chat::{Chat, ChatId, ChatKind, Member, NetworkId};
pub use client::{Client, NetworkView, Positions};
pub use file::{read_networks, write_networks};
pub use history::{History, Kind, Message, MessageId};
pub use interface::{Change, Closed, Input, Output, Problem, SendId, State};
pub use network::{COMMANDS, Completion};
pub use plugin::{Plugin, run};
pub use settings::{Fingerprint, Settings};

#[cfg(target_os = "wasi")]
text_editor_interface::plugin!(start);

#[cfg(target_os = "wasi")]
fn start() -> std::io::Result<()> {
    text_editor_interface::run(async |messages, editor| {
        run(text_editor_interface::clock::Clock::system(), messages, editor).await;
    })
}
