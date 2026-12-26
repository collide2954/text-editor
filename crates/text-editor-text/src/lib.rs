mod arguments;
mod change;
mod comment;
mod document;
mod history;
mod indent;
mod matches;
mod search;
mod selection;
mod text;

pub use arguments::{Arguments, arguments};
pub use change::{Change, ChangeError, Edit, Side};
pub use document::{Document, Lock, Motion};
pub use indent::{Blocks, Syntax, indent_unit};
pub use matches::{MOST_DIFFERENCES, matches};
pub use search::Query;
pub use selection::{Selection, Selections};
pub use text::{Place, Text};
