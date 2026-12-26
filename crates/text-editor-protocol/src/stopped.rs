//! A step of Git that has stopped before its end, such as a merge with conflicts.

use serde::{Deserialize, Serialize};

use crate::repository::LastCommit;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum StepKind {
    Merge,
    Rebase,
    CherryPick,
    Revert,
    /// `git am`, which applies commits from mails.
    Mails,
}

impl StepKind {
    /// Returns the name in Git.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Merge => "merge",
            Self::Rebase => "rebase",
            Self::CherryPick => "cherry-pick",
            Self::Revert => "revert",
            Self::Mails => "am",
        }
    }
}

/// A step that has stopped, with its state.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stopped {
    pub kind: StepKind,
    /// The branch or the commit that a merge brings in, or the new base of a rebase.
    pub other: Option<String>,
    /// The branch that a rebase moves.
    pub branch: Option<String>,
    /// The commit that a rebase, a cherry-pick or a revert works on.
    pub commit: Option<LastCommit>,
    /// The number of this commit, counted from 1, and of all commits.
    pub progress: Option<(u64, u64)>,
}

/// The acts on a stopped step.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum StopAct {
    /// Continues with the staged changes. A commit finishes a merge instead.
    Continue,
    /// Continues without the current commit.
    Skip,
    /// Returns to the state before the step.
    Abort,
}

/// The state after an act on a stopped step.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Resumed {
    Finished,
    /// The next commit has conflicts in these files.
    Conflicts {
        paths: Vec<String>,
    },
    /// The step has stopped for another reason, such as a plan that says so.
    Stopped,
}
