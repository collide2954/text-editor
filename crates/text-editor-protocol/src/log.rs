//! The commits of a repository.

use serde::{Deserialize, Serialize};

use crate::repository::ChangedFile;

/// A commit in a list.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Commit {
    /// The hash.
    pub id: String,
    /// The abbreviated hash.
    pub short: String,
    /// The first line of the message.
    pub title: String,
    pub author: String,
    /// The time when the author made the changes, in seconds since 1970.
    pub time: i64,
    /// The branches and the tags at this commit.
    pub names: Vec<String>,
}

/// The commits of the current branch.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Log {
    /// The full path of the top folder.
    pub folder: String,
    /// The current branch, or `None` if `HEAD` is detached.
    pub branch: Option<String>,
    /// The commits, with the last one first.
    pub commits: Vec<Commit>,
    /// Whether the branch has older commits than these.
    pub has_more: bool,
}

/// The person who has made a commit from the changes of an author.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Committer {
    pub name: String,
    pub mail: String,
    pub time: i64,
}

/// A commit with its message and its changes.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WholeCommit {
    pub commit: Commit,
    /// The mail address of the author.
    pub mail: String,
    /// The committer, if this is not the author.
    pub committer: Option<Committer>,
    /// The abbreviated hashes of the commits before this one. A merge has at least two.
    pub parents: Vec<String>,
    pub message: String,
    /// The changed files with their diffs. For a merge, these are only the changes that none of its
    /// parents has, such as the ones that solve a conflict.
    pub files: Vec<ChangedFile>,
}
