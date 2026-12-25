//! The client for Telegram, without any drawing.

mod secrets;
mod vault;

pub use secrets::{Identity, Secrets, Session};
pub use vault::{Keyring, Vault};
