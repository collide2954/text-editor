//! The stash of a Git repository, which keeps changes beside the commits.

use serde::{Deserialize, Serialize};

/// Changes in the stash.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stash {
    /// The hash of the commit that keeps the changes.
    pub id: String,
    /// The branch and the message, such as `On main: Try a cache`.
    pub title: String,
    /// The time in seconds since 1970.
    pub time: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum StashStep {
    /// Moves the changes in tracked files into the stash.
    Save {
        /// Can be empty. Git then writes the last commit into the title.
        message: String,
        /// Whether the untracked files move too.
        with_untracked: bool,
    },
    /// Adds the changes in the stash to the files.
    Apply {
        id: String,
        /// Whether the changes leave the stash then. After a conflict they stay.
        drops: bool,
    },
    /// Removes changes from the stash.
    Drop { id: String },
    /// Moves dropped changes back into the stash.
    Restore(Stash),
}

/// The result of a step with the stash.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Stashed {
    /// Git found nothing that it can stash.
    Nothing,
    Saved(Stash),
    Applied,
    /// The changes are in the files, and conflict with the text in these ones.
    Conflicts {
        paths: Vec<String>,
    },
    Dropped(Stash),
    Restored,
}
