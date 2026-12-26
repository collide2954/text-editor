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
}
