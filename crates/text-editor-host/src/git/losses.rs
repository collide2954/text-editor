//! The changes that an abort or a skip of a stopped step discards, and a copy of them.
//!
//! In a rebase, Git resets all tracked files. In the other steps, it resets only the files with staged
//! changes or with a conflict, and the changes in other files stay. The copy has only the changes of the
//! user that go. `git apply` would refuse a change that is still there.

use std::collections::BTreeSet;
use std::{fs, io};

use text_editor_protocol::{Area, ChangeState, Discard, Problem, StepKind};

use super::arrange::{Stores, add_diff};
use super::discarded::note_original;
use super::look::{Entry, Look};
use super::originals::{self, Original};
use super::{list_of, refuse, undo};
use crate::files::system;

/// The maximum length of the paths for one process. Windows allows 32,767 characters in a command line.
const LONGEST_LIST: usize = 16_000;

/// Arguments that leave submodules out. Git does not reset the files in their folders.
const NO_SUBMODULES: &str = "--ignore-submodules=all";

/// Whether an abort or a skip discards a change.
fn goes(kind: StepKind, entry: &Entry) -> bool {
    match entry.area {
        _ if entry.state == ChangeState::Submodule => false,
        Area::Untracked => false,
        Area::Staged => true,
        Area::Unstaged => {
            kind == StepKind::Rebase || matches!(entry.state, ChangeState::Conflict { .. })
        }
    }
}

/// The files with changes of the user that an abort or a skip discards.
#[derive(Debug)]
pub struct AtRisk {
    pub paths: BTreeSet<String>,
    /// Whether the files have all changes since the last commit.
    is_all: bool,
}

/// Finds the changes of the user that an abort or a skip discards. The files that are still as Git has
/// left them are not among them, because the same step creates them again.
pub fn at_risk(look: &Look, kind: StepKind, entries: &[Entry]) -> Result<AtRisk, String> {
    let since = |start: &str| {
        let diff = ["--no-optional-locks", "diff", "--name-only", "-z", "--no-ext-diff"];
        let rest = ["--no-textconv", "--no-renames", NO_SUBMODULES, start, "--"];
        let list = look.git(&[&diff[..], &rest].concat())?;
        let paths = list.split('\0').filter(|path| !path.is_empty()).map(str::to_owned);
        Ok::<BTreeSet<_>, String>(paths.collect())
    };
    let all = since("HEAD")?;
    // Git keeps the state in which it has left the files, but not in each version for each kind of step.
    // Without this state, all changes since the last commit count.
    let own = since("AUTO_MERGE").unwrap_or_else(|_| all.clone());
    let gone = entries.iter().filter(|entry| goes(kind, entry));
    let gone: BTreeSet<_> = gone.flat_map(Entry::paths).collect();
    // A file with the text of the last commit loses nothing.
    let is_own = |path: &&String| own.contains(*path) && gone.contains(path.as_str());
    let paths: BTreeSet<_> = all.iter().filter(is_own).cloned().collect();
    Ok(AtRisk { is_all: paths.len() == all.len(), paths })
}

/// Checks that Git can reset the files, because some of its steps stop halfway.
pub fn check(look: &Look, kind: StepKind, entries: &[Entry]) -> Result<(), Problem> {
    let is_staged =
        |path: &str| entries.iter().any(|other| other.area == Area::Staged && other.path == path);
    let is_mixed = |own: &&Entry| {
        let is_file = own.area == Area::Unstaged && own.state != ChangeState::Submodule;
        is_file && (own.state == ChangeState::New || is_staged(&own.path))
    };
    let mixed: Vec<_> = entries.iter().filter(is_mixed).map(|own| &own.path).collect();
    if !mixed.is_empty() && kind != StepKind::Rebase {
        let names = list_of(mixed);
        return refuse(format!("Stage or discard the unstaged changes in {names} first"));
    }
    // Git would replace such a file without a question if `.gitignore` has its name.
    let removed =
        entries.iter().filter(|own| own.area == Area::Staged).filter_map(|own| match &own.state {
            ChangeState::Deleted => Some(&own.path),
            ChangeState::Renamed { from } => Some(from),
            _ => None,
        });
    let is_there = |path: &&String| {
        let file = fs::symlink_metadata(look.top.join(path));
        // On Windows, both names of a file can differ only in their case.
        let is_same =
            |own: &Entry| own.path != **path && own.path.to_lowercase() == path.to_lowercase();
        file.is_ok_and(|file| !file.is_dir()) && !entries.iter().any(is_same)
    };
    match removed.into_iter().find(is_there) {
        Some(path) => {
            refuse(format!("{path} exists again as a new file. Rename or delete it first"))
        }
        None => Ok(()),
    }
}

/// Writes a copy of the changes of the user that go, and returns its ID. Without any, there is no copy.
pub fn keep(
    look: &Look,
    kind: StepKind,
    entries: &[Entry],
    stores: &Stores,
) -> Result<Option<String>, Problem> {
    let AtRisk { paths, is_all } = at_risk(look, kind, entries).map_err(Problem::System)?;
    if paths.is_empty() {
        return Ok(None);
    }
    let is_unclear =
        |own: &&Entry| !own.has_exact_path && own.paths().any(|path| paths.contains(path));
    // Without a list of paths, Git also finds a name that is not UTF-8.
    if let Some(entry) = entries.iter().find(is_unclear).filter(|_| !is_all) {
        let text = format!("The name of {} is not UTF-8. Use Git in the terminal", entry.path);
        return refuse(text);
    }
    let mut is_empty = true;
    let (id, _) = stores.discarded.write(&look.project.folder, false, |id, copy| {
        let place = |number| stores.discarded.place(id, number);
        let exact = paths.iter().enumerate();
        let exact = exact.map(|(number, path)| Original::keep(look, path, None, place(number)));
        let exact: io::Result<Vec<_>> = exact.filter_map(Result::transpose).collect();
        let mut exact = exact.map_err(system)?;
        originals::add_before(look, &mut exact, &place(paths.len()))?;
        for own in &exact {
            note_original(copy, own).map_err(system)?;
        }
        let start = copy.metadata().map_err(system)?.len();
        // The names in the question and in the copy are the same, also for a renamed file.
        let all = [NO_SUBMODULES, "--no-renames", "HEAD", "--"];
        let paths = paths.iter().map(String::as_str);
        let groups = if is_all { vec![Vec::new()] } else { groups(paths) };
        for paths in groups {
            add_diff(look, copy, &[&all[..], &paths].concat())?;
        }
        // The filters of the repository run only for the patches, and can remove the difference.
        let has_patch = copy.metadata().map_err(system)?.len() != start;
        is_empty = !has_patch && exact.iter().all(Original::is_unused);
        Ok(())
    })?;
    if is_empty {
        stores.discarded.delete(&id);
        return Ok(None);
    }
    Ok(Some(id))
}

/// Describes a copy after the abort or the skip. If Git has left all its files as they were, this deletes
/// the copy.
pub fn after(look: &Look, id: String, stores: &Stores) -> Result<Option<Discard>, Problem> {
    if undo::is_unused(look, &id, stores)? {
        stores.discarded.delete(&id);
        return Ok(None);
    }
    undo::describe(look, id, stores).map(Some)
}

/// Divides paths into groups that are short enough for a command line.
fn groups<'a>(paths: impl IntoIterator<Item = &'a str>) -> Vec<Vec<&'a str>> {
    let mut groups: Vec<Vec<&str>> = Vec::new();
    let mut room = 0_usize;
    for path in paths {
        let rest = room.checked_sub(path.len() + 1);
        room = rest.unwrap_or_else(|| LONGEST_LIST.saturating_sub(path.len() + 1));
        match groups.last_mut().filter(|_| rest.is_some()) {
            Some(group) => group.push(path),
            None => groups.push(vec![path]),
        }
    }
    groups
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_list_of_paths_has_groups() {
        let long = "a".repeat(LONGEST_LIST);
        let half = "b".repeat(LONGEST_LIST / 2 - 1);
        let paths = [long.as_str(), &half, &half, "c", "d"];
        let expected = [vec![long.as_str()], vec![&half, &half], vec!["c", "d"]];
        assert_eq!(groups(paths), expected);
        assert_eq!(groups([]), Vec::<Vec<&str>>::new());
    }
}
