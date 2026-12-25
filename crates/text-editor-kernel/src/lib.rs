//! A client for the kernels of Jupyter, which run code and tell what it gives.

mod message;
mod table;

pub use message::{Message, Signer};
pub use table::{Table, tables};
