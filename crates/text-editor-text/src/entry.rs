use serde::{Deserialize, Serialize};

use crate::{Change, Selections};

/// A part of the history of a document. A journal stores the first text and all entries after it, and
/// builds the document with its undo tree from them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Entry {
    Change {
        change: Change,
        /// The selections before a new undo step, or `None` if the change joins the current step.
        before: Option<Selections>,
        after: Selections,
    },
    /// The undo and redo from the current step to this one.
    Go { step: usize },
    /// The step whose text was saved, or `None` if no step has the saved text.
    Saved { step: Option<usize> },
    /// The step is a part of a change of more than one document.
    Shared { step: usize, shared: Shared },
}

/// A change of more than one document, from the view of one of them. An undo or a redo in one document can
/// then follow in the others, also after they come back from a journal.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Shared {
    /// A random number, which is the same in all documents of the change.
    pub change: u64,
    /// The number of documents of the change.
    pub count: usize,
    /// The number of this document, from 0.
    pub own: usize,
    /// The names of all documents of the change, or nothing if it has too many.
    pub names: Vec<String>,
}
