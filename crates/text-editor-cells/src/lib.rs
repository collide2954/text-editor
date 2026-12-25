//! The cells of a document or a script with Python, and which of their results are old.
//!
//! This crate reads text only. It runs nothing and opens no file.

mod book;
mod cells;
mod names;

pub use book::{Book, CellId, Status};
pub use cells::{Cell, Format, cells};
pub use names::{Effect, Names, names};
