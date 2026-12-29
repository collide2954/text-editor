//! The changes in a Git repository since its last commit, and the choice of a part of them.

use serde::{Deserialize, Serialize};

use crate::branches::{DeletedBranch, Start, Switch};
use crate::log::Commit;
use crate::stash::{Stash, StashStep};
use crate::stopped::{StopAct, Stopped};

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
    /// The step that has stopped before its end, such as a merge with conflicts.
    pub stopped: Option<Stopped>,
    /// The files that the user has changed since this step has stopped, if an abort or a skip discards
    /// the changes.
    pub at_risk: Vec<String>,
    /// The changes in the stash, with the newest first.
    pub stashes: Vec<Stash>,
    /// The last commits that the upstream does not have. `Upstream::distance` counts all of them.
    pub unpushed: Vec<Commit>,
    /// The last commits that only the upstream has.
    pub unpulled: Vec<Commit>,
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
    UndoDiscard {
        id: String,
    },
    /// Finds the branches that a push, a fetch and a pull can use, without a connection to a server.
    Remotes,
    Push(Push),
    /// Gets the new commits of one remote, or of all with `None`.
    Fetch {
        remote: Option<String>,
    },
    /// Gets the new commits of one branch on a server. `Combine` then adds them to the current branch.
    FetchBranch(RemoteBranch),
    Combine(Combination),
    /// Finds the local branches and the ones on servers.
    Branches,
    Switch(Switch),
    /// Creates a branch and stays on the current one.
    CreateBranch {
        name: String,
        start: Start,
    },
    RenameBranch {
        from: String,
        to: String,
    },
    DeleteBranch {
        name: String,
        /// Its last commit in the answer that the window shows.
        commit: String,
        /// Whether the user knows that the branch has commits that no other branch has.
        is_sure: bool,
    },
    RestoreBranch(DeletedBranch),
    /// Finds the last commits of the current branch, and at most `count` of them.
    Log {
        count: usize,
    },
    /// Reads a commit with its changes.
    Show {
        /// The hash.
        id: String,
    },
    /// Reads changes in the stash like a commit.
    ShowStash {
        id: String,
    },
    Stash(StashStep),
    /// Continues or aborts a stopped step.
    Resume {
        /// The step in the answer that the window shows.
        stopped: Stopped,
        act: StopAct,
    },
}

impl GitStep {
    /// Whether the step talks to a server. `Call::StopGit` can stop it.
    pub const fn needs_server(&self) -> bool {
        matches!(self, Self::Push(_) | Self::Fetch { .. } | Self::FetchBranch(_))
    }
}

/// A branch on a server.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct RemoteBranch {
    /// The name of the remote, such as `origin`.
    pub remote: String,
    pub branch: String,
}

impl std::fmt::Display for RemoteBranch {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}/{}", self.remote, self.branch)
    }
}

/// A branch on a server as the last fetch or push has seen it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Target {
    pub name: RemoteBranch,
    /// Its last commit, or `None` if the branch is not known here.
    pub commit: Option<String>,
    /// The number of commits that only the current branch has, and that only this branch has.
    pub distance: Option<(u64, u64)>,
}

/// The current branch and the branches on servers.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Remotes {
    /// The current branch, or `None` if `HEAD` is detached.
    pub branch: Option<String>,
    /// The last commit of the current branch, or `None` before the first one.
    pub commit: Option<String>,
    /// The names of the remotes. The first one is the one for a new branch.
    pub names: Vec<String>,
    /// The branch that the current branch follows, if it is on a server.
    pub upstream: Option<Target>,
    /// The branch with the same name on the remote for a push, if it is not the upstream. It may not
    /// exist yet.
    pub push: Option<Target>,
    /// All known branches on servers.
    pub branches: Vec<RemoteBranch>,
}

/// Whether a push with force can change a branch with this name. The history of a main branch never
/// changes.
pub const fn can_force(branch: &str) -> bool {
    !branch.eq_ignore_ascii_case("main") && !branch.eq_ignore_ascii_case("master")
}

/// Sends the commits of the current branch to a server.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Push {
    /// The current branch and its last commit in the answer that the window shows.
    pub branch: String,
    pub commit: String,
    pub to: RemoteBranch,
    /// Whether the current branch follows the other one from now on.
    pub sets_upstream: bool,
    /// The last commit of the branch on the server that a push with force may replace. If the server
    /// has another one, the push fails.
    pub replaces: Option<String>,
}

/// Adds the commits of another branch to the current one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Combination {
    /// The current branch and its last commit in the answer that the window shows.
    pub branch: String,
    pub commit: Option<String>,
    /// The name of the other branch, for the message of a merge.
    pub from: String,
    /// The last commit of the other branch.
    pub other: String,
    /// What to do if both branches have new commits. `None` is the setting of the repository.
    pub how: Option<Combine>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Combine {
    /// Makes a commit with both sides.
    Merge,
    /// Moves the own commits after the other ones.
    Rebase,
}

/// The result of a combination.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Combined {
    /// The branch has all commits of the other one already.
    Nothing,
    /// The branch had no commits of its own.
    Forward {
        commits: u64,
    },
    Merged {
        commits: u64,
    },
    Rebased {
        /// The number of own commits after the other ones.
        own: u64,
        /// The number of own commits that Git left out, because the other branch has their changes.
        left_out: u64,
        commits: u64,
    },
    /// Both branches have new commits, and the settings do not choose between a merge and a rebase.
    /// Nothing has changed.
    Undecided {
        own: u64,
        commits: u64,
    },
    /// The merge or the rebase waits until the user solves the conflicts in these files.
    Conflicts {
        how: Combine,
        paths: Vec<String>,
    },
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
