//! The cells of a document or a script with Python, and which of their results are old.
//!
//! This crate reads text only. It runs nothing and opens no file.

mod cells;

pub use cells::{Cell, Format, cells};
