//! The Python cells of a document or a script, and the results that are out of date.
//!
//! This module only parses text. It does not run code or open files.

mod book;
mod change;
mod magic;
mod names;
mod parameter;
mod split;
mod syntax;

pub use book::{Book, CellId, Dependents, Status};
pub use change::Change;
pub use magic::runnable;
pub use names::{Effect, Names, names};
pub use parameter::{Parameter, expressions, parameter};
pub use split::{Cell, Format, cells};
pub use syntax::STACK;
