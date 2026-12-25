//! The client for Telegram, without any drawing.

mod account;
mod clock;
mod secrets;
pub mod telegram;
mod vault;

pub use account::{Account, Told, worded};
pub use clock::Clock;
pub use secrets::{Identity, Secrets, Session};
pub use vault::{Keyring, Vault};
