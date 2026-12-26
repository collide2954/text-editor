//! The local branches of a repository, and the steps that change them.

use serde::{Deserialize, Serialize};

use crate::repository::RemoteBranch;

/// A local branch, or a branch on a server as the last fetch or push has seen it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Branch {
    /// The name, such as `topic` or `origin/topic`.
    pub name: String,
    /// The two parts of the name, for a branch on a server.
    pub server: Option<RemoteBranch>,

    /// The hash of the last commit.
    pub commit: String,
    /// The first line of the last commit.
    pub title: String,
    /// The branch that this one follows, such as `origin/topic`.
    pub upstream: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Branches {
    /// The current branch, or `None` if `HEAD` is detached.
    pub current: Option<String>,
    /// The last commit of the current branch, or `None` before the first one.
    pub commit: Option<String>,
    /// The local branches before the ones on servers. The last current branch is the first one, and
    /// the others follow by the date of their last commit.
    pub list: Vec<Branch>,
}

/// The first commit of a new branch.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Start {
    /// The last commit of a local branch.
    Branch(String),
    /// The last commit of a branch such as `origin/topic`.
    Remote {
        name: String,
        /// Whether the new branch follows it. If not, the settings of Git decide.
        follows: bool,
    },
    /// The hash of a commit.
    Commit(String),
}

/// Makes another branch the current one. The changes that are not in a commit come along.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Switch {
    pub to: String,
    /// The first commit of `to`, if the branch is new.
    pub start: Option<Start>,
    /// Whether the changes go into the stash if they cannot move to the other branch.
    pub stashes: bool,
}

/// A deleted branch, with all that brings it back.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeletedBranch {
    pub name: String,
    pub commit: String,
    /// The names and the values of its settings, such as the branch that it follows.
    pub settings: Vec<(String, String)>,
}

/// The result of a step with a branch.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Branched {
    /// The branch is new, is back or has its new name.
    Done,
    /// `is_stashed` is set if the changes are in the stash now.
    Switched {
        is_stashed: bool,
    },
    /// The changes in these files cannot move to the other branch. Nothing has changed.
    InWay {
        paths: Vec<String>,
    },
    Deleted(DeletedBranch),
    /// The branch has this number of commits that no other branch has. Nothing has changed.
    OnlyHere {
        commits: u64,
    },
}
