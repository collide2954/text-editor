//! The Telegram plugin. One half is the client, which keeps the connection to Telegram. The other half
//! shows the chats in the editor.

mod account;
mod chats;
pub mod messages;
mod picture;
mod plugin;
mod real;
mod secrets;
mod serve;
mod sign_in;
pub mod telegram;
mod transfer;
pub mod voice;

pub use account::{Account, Told, worded};
pub use chats::Chats;
pub use plugin::run;
pub use real::Grammers;
pub use secrets::{Identity, Kept, Secrets, Session};
pub use serve::{LONGEST_TEXT, PAGE, serve};
pub use sign_in::{Ask, sign_in, sign_out};
pub use text_editor_interface::clock::Clock;
pub use transfer::LONGEST_CAPTION;

#[cfg(target_os = "wasi")]
text_editor_interface::plugin!(start);

#[cfg(target_os = "wasi")]
fn start() -> std::io::Result<()> {
    text_editor_interface::run(async |messages, editor| {
        run(&Grammers, &Clock::system(), messages, editor).await;
    })
}
