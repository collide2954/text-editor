//! The changes in a Git repository since its last commit, and the choice of a part of them.

use serde::{Deserialize, Serialize};

/// The branch of a repository and its changes since the last commit.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Repository {
    /// The full path of the top folder.
    pub folder: String,
    /// The current branch, or `None` if `HEAD` is detached.
    pub branch: Option<String>,
    /// The last commit, or `None` before the first one.
    pub last: Option<LastCommit>,
    pub upstream: Option<Upstream>,
    /// The branch or the commit that a merge in progress brings in.
    pub merges: Option<String>,
    /// The changed files, in the order of the areas and then of the paths.
    pub files: Vec<ChangedFile>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LastCommit {
    /// The abbreviated hash.
    pub id: String,
    /// The first line of the message.
    pub title: String,
}

/// The branch on a server that the current branch follows.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Upstream {
    pub name: String,
    /// The number of commits that only the current branch has, and that only the upstream has. This
    /// is `None` if the upstream does not exist any more.
    pub distance: Option<(u64, u64)>,
}

/// The place of a change on its way into a commit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Area {
    /// A file that Git does not track yet.
    Untracked,
    /// The difference between the staged version and the file on the disk.
    Unstaged,
    /// The difference between the last commit and the staged version.
    Staged,
}

/// A changed file in one area. A file with staged and unstaged changes is in both.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangedFile {
    pub area: Area,
    /// The path relative to the top folder, with `/` as the separator.
    pub path: String,
    pub state: ChangeState,
    /// A number for everything that the window has about this change. It is another one as soon as
    /// the state or the visible diff would be another one.
    pub id: u64,
    /// The diff, if the window has asked for it.
    pub diff: Option<Diff>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ChangeState {
    New,
    /// An untracked folder, whose files Git does not list.
    NewFolder,
    Modified,
    Deleted,
    Renamed {
        from: String,
    },
    /// A file became a link, or the other way round.
    Retyped,
    /// Another commit of a submodule.
    Submodule,
    /// The two sides of a merge have changed the file in different ways.
    Conflict {
        /// Whether the file still has the marks that Git writes around the two versions.
        has_marks: bool,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Diff {
    /// The changes that no line shows, such as a new mode.
    pub notes: Vec<String>,
    pub hunks: Vec<Hunk>,
    /// Whether single lines can be staged. Otherwise only the whole file can.
    pub is_divisible: bool,
}

/// A block of changed lines, with some lines around them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hunk {
    /// The line that Git writes above the block, such as `@@ -1,3 +1,4 @@ fn main() {`.
    pub head: String,
    /// The number of its first line in the new version, counted from 1.
    pub start: usize,
    pub lines: Vec<HunkLine>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HunkLine {
    pub kind: HunkLineKind,
    /// The line with its sign, as Git writes it.
    pub text: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum HunkLineKind {
    Kept,
    Old,
    New,
    /// A line of Git, which says that the line above it ends without a line break.
    Note,
}

impl HunkLineKind {
    /// Whether the line is a change that can be staged.
    pub const fn is_change(self) -> bool {
        matches!(self, Self::Old | Self::New)
    }
}

/// The part of a changed file that the user has chosen.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChosenPart {
    pub area: Area,
    pub path: String,
    /// The `id` of the file in the answer that the window shows.
    pub id: u64,
    /// The indexes of the chosen lines, counted over all blocks of the diff. `None` is the whole
    /// file.
    pub lines: Option<Vec<usize>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum StageAct {
    Stage,
    Unstage,
    /// Removes the changes from the working tree. The host keeps them for 30 days.
    Discard,
}

/// A step in a repository.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum GitStep {
    /// Finds the last discarded changes that are not back yet.
    LastDiscard,
    /// Brings discarded changes back. If one of them does not fit any more, the host changes nothing.
    UndoDiscard { id: String },
}

/// Changes that the user has discarded.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Discard {
    pub id: String,
    /// The changed files, relative to the top folder. A folder ends with `/`.
    pub paths: Vec<String>,
    /// The time since the discard, in seconds.
    pub age: u64,
}

/// The content of a new commit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CommitContent {
    Staged,
    /// All changes in the files that Git tracks.
    Tracked,
    /// The last commit with the staged changes, which replaces the last commit.
    Amended,
}

/// A commit that the user can still describe.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Draft {
    /// The start of the message, such as the one of the commit that changes. It can be empty.
    pub message: String,
    /// A number for the content of the commit.
    pub id: u64,
    /// The branch on a server that already has the commit that changes.
    pub pushed_to: Option<String>,
    /// The changed files with their diffs.
    pub files: Vec<ChangedFile>,
}
