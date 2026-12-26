//! The files that another version brings into the working tree.
//!
//! Git overwrites ignored files without a message, and it lists the files in the way only in many lines.
//! So a pull and a switch look for them before they start.

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::fs;

use text_editor_protocol::{Area, Problem};

use super::look::{Entry, Look};
use super::{command, list_of, refuse, run_with_input};
use crate::files::system;

/// Paths in a repository. `Readme` and `README` are the same file on most disks of Windows and macOS, and
/// `core.ignorecase` is true there.
struct Paths {
    ignores_case: bool,
    paths: BTreeSet<String>,
}

impl Paths {
    fn new<'a>(ignores_case: bool, paths: impl IntoIterator<Item = &'a str>) -> Self {
        let mut own = Self { ignores_case, paths: BTreeSet::new() };
        own.paths = paths.into_iter().map(|path| own.folded(path).into_owned()).collect();
        own
    }

    fn contains(&self, path: &str) -> bool {
        self.paths.contains(&*self.folded(path))
    }

    fn folded<'a>(&self, path: &'a str) -> Cow<'a, str> {
        if self.ignores_case { path.to_lowercase().into() } else { path.into() }
    }
}

/// The files that differ between two versions.
pub struct Coming {
    ignores_case: bool,
    changes: Vec<Change>,
}

struct Change {
    path: String,
    is_deleted: bool,
}

impl Coming {
    /// Compares two versions. `None` is the state before the first commit.
    pub fn new(look: &Look, base: Option<&str>, other: &str) -> Result<Self, Problem> {
        let base = match base {
            Some(base) => base.to_owned(),
            None => look.git(&["hash-object", "-t", "tree", "--stdin"]).map_err(Problem::System)?,
        };
        let options = ["-r", "-z", "--name-status", "--no-renames"];
        let arguments = [&["diff-tree"], &options[..], &[base.trim_end(), other, "--"]].concat();
        let list = look.git(&arguments).map_err(Problem::System)?;
        let mut parts = list.split_terminator('\0');
        let mut changes = Vec::new();
        while let (Some(sign), Some(path)) = (parts.next(), parts.next()) {
            changes.push(Change { path: path.to_owned(), is_deleted: sign == "D" });
        }
        Ok(Self { ignores_case: ignores_case(look), changes })
    }

    /// Returns all files that some commits change. A rebase writes each of these versions, so the list has
    /// also the files that the last commit no longer has.
    pub fn on_the_way(look: &Look, base: &str, commit: &str) -> Result<Self, Problem> {
        let list = look.git(&["rev-list", &format!("{base}..{commit}"), "--"]);
        let options =
            ["--stdin", "-r", "-m", "-z", "--name-only", "--no-commit-id", "--no-renames"];
        let mut git = look.command();
        git.arg("diff-tree").args(options);
        let paths = list.and_then(|list| run_with_input(&mut git, list.into_bytes()));
        let paths = String::from_utf8_lossy(&paths.map_err(Problem::System)?).into_owned();
        let paths: BTreeSet<_> = paths.split_terminator('\0').collect();
        let change = |path: &str| Change { path: path.to_owned(), is_deleted: false };
        let changes = paths.into_iter().map(change).collect();
        Ok(Self { ignores_case: ignores_case(look), changes })
    }

    /// Returns the files that a merge of two commits changes in the first one. If one side has renamed a
    /// folder, Git moves the new files of the other side into it. Returns `None` if Git cannot tell this,
    /// which is so before version 2.38.
    pub fn merged(look: &Look, commit: &str, other: &str) -> Result<Option<Self>, Problem> {
        // The repository is trusted, because a merge can run its programs.
        let mut git = command(&look.top);
        let output =
            git.args(["merge-tree", "--write-tree", "--no-messages", commit, other]).output();
        let output = output.map_err(system)?;
        // A merge with conflicts has the code 1.
        if !output.status.success() && output.status.code() != Some(1) {
            return Ok(None);
        }
        let text = String::from_utf8_lossy(&output.stdout);
        let tree =
            text.lines().next().filter(|line| line.bytes().all(|own| own.is_ascii_hexdigit()));
        tree.filter(|tree| !tree.is_empty())
            .map(|tree| Self::new(look, Some(commit), tree))
            .transpose()
    }

    /// Returns the files with changes of the user that the other version changes too.
    pub fn changed(&self, entries: &[Entry]) -> Vec<String> {
        let paths = Paths::new(self.ignores_case, self.changes.iter().map(|own| own.path.as_str()));
        let is_changed = |entry: &&Entry| {
            entry.area != Area::Untracked && entry.paths().any(|path| paths.contains(path))
        };
        let own: BTreeSet<_> = entries.iter().filter(is_changed).map(|own| &own.path).collect();
        own.into_iter().cloned().collect()
    }

    /// Checks that no file outside of Git is in the place of a new one. `what` is the subject of the
    /// error message.
    pub fn check(&self, look: &Look, what: &str) -> Result<(), Problem> {
        let tracked = look.git(&["ls-files", "-z"]).map_err(Problem::System)?;
        let tracked = Paths::new(self.ignores_case, tracked.split_terminator('\0'));
        self.check_beside(look, &format!("{what} would overwrite the untracked"), &tracked)
    }

    /// Checks that no file is in the place of a new one.
    pub fn check_all(&self, look: &Look, what: &str) -> Result<(), Problem> {
        let none = Paths::new(self.ignores_case, []);
        self.check_beside(look, &format!("{what} would overwrite"), &none)
    }

    fn check_beside(&self, look: &Look, start: &str, tracked: &Paths) -> Result<(), Problem> {
        let coming = self.changes.iter().filter(|own| !own.is_deleted);
        let in_way: BTreeSet<_> =
            coming.filter_map(|own| in_way(look, &own.path, tracked)).collect();
        if in_way.is_empty() {
            return Ok(());
        }
        let it = if in_way.len() == 1 { "it" } else { "them" };
        refuse(format!("{start} {}. Move {it} away first", list_of(&in_way)))
    }
}

fn ignores_case(look: &Look) -> bool {
    let value = look.git(&["config", "--type=bool", "--get", "core.ignorecase"]);
    value.is_ok_and(|value| value.trim_end() == "true")
}

/// Returns what is in the place of a new file and not in Git.
fn in_way(look: &Look, path: &str, tracked: &Paths) -> Option<String> {
    let ends = path.match_indices('/').map(|(at, _)| at).chain([path.len()]);
    for end in ends {
        let part = &path[..end];
        let place = look.top.join(part);
        let kind = fs::symlink_metadata(&place).ok()?.file_type();
        if !kind.is_dir() {
            return (!tracked.contains(part)).then(|| part.to_owned());
        }
    }
    // A folder has the name of the new file.
    let case = if tracked.ignores_case { ",icase" } else { "" };
    let path = format!(":(literal{case}){path}");
    let files = look.git(&["ls-files", "-z", "--others", "--", &path]);
    files.unwrap_or_default().split_terminator('\0').next().map(str::to_owned)
}
