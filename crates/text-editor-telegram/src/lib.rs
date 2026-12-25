//! The client for Telegram, without any drawing.

mod account;
mod clock;
mod secrets;
mod sign_in;
pub mod telegram;
mod vault;

pub use account::{Account, Told, worded};
pub use clock::Clock;
pub use secrets::{Identity, Secrets, Session};
pub use sign_in::{Ask, Question, sign_in, sign_out};
pub use vault::{Keyring, Vault};
