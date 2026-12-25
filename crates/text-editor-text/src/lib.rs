mod change;
mod comment;
mod document;
mod history;
mod matches;
mod search;
mod selection;
mod text;

pub use change::{Change, ChangeError, Edit, Side};
pub use document::{Document, Lock, Motion};
pub use matches::{MOST_DIFFERENCES, matches};
pub use search::Query;
pub use selection::{Selection, Selections};
pub use text::{Place, Text};
