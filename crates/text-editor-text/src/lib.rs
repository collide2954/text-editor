mod change;
mod document;
mod history;
mod selection;
mod text;

pub use change::{Change, ChangeError, Edit, Side};
pub use document::{Document, Motion};
pub use selection::{Selection, Selections};
pub use text::{Place, Text};
