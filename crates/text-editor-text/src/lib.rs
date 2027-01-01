mod area;
mod arguments;
mod change;
mod comment;
mod document;
mod entry;
mod history;
mod indent;
mod matches;
mod movement;
mod object;
mod parts;
mod replacement;
mod search;
mod selection;
mod tags;
mod text;

pub use area::{Area, Piece, Shape};
pub use arguments::{Arguments, arguments};
pub use change::{Change, ChangeError, Edit, Side};
pub use comment::Signs;
pub use document::{Document, Entries, Lock, Motion, joined};
pub use entry::{Entry, Shared};
pub use indent::{Blocks, Starts, Syntax, indent_unit};
pub use matches::{MOST_DIFFERENCES, matches};
pub use movement::{
    Extent, Find, Movement, Reach, Size, Use, brackets_at, has_spaces, is_in_word, word_at,
};
pub use object::Object;
pub use parts::Parts;
pub use replacement::Replacement;
pub use search::{Match, Query, positions};
pub use selection::{Selection, Selections};
pub use tags::Tags;
pub use text::{Place, Text};
