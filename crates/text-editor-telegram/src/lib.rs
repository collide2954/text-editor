//! The client for Telegram, without any drawing.

mod account;
mod clock;
mod commands;
mod real;
mod secrets;
mod serve;
mod sign_in;
pub mod telegram;
mod vault;

pub use account::{Account, Told, worded};
pub use clock::Clock;
pub use commands::{check, leave};
pub use real::Grammers;
pub use secrets::{Identity, Secrets, Session};
pub use serve::{LONGEST_TEXT, PAGE, serve};
pub use sign_in::{Ask, Question, sign_in, sign_out};
pub use vault::{Kept, Keyring, Vault};
