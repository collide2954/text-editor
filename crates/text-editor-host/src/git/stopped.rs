//! The steps of Git that have stopped before their end, such as a merge with conflicts. The user can
//! continue or abort them.

use std::fs;
use std::path::{Path, PathBuf};

use text_editor_protocol::{
    Area, ChangeState, Discard, Problem, Resumed, StepKind, StopAct, Stopped,
};

use super::arrange::Stores;
use super::look::{Entry, Look};
use super::{act, list_of, losses, refuse};

/// The folder in which Git keeps the state of the current working tree.
struct State<'a> {
    look: &'a Look,
    folder: PathBuf,
}

impl State<'_> {
    /// Whether the file, the folder or the reference exists.
    fn has(&self, name: &str) -> bool {
        // With the format `reftable`, `CHERRY_PICK_HEAD` is not a file.
        let is_reference = || {
            name.ends_with("_HEAD")
                && self.folder.join("reftable").exists()
                && self.look.git(&["rev-parse", "--verify", "--quiet", name]).is_ok()
        };
        self.folder.join(name).exists() || is_reference()
    }

    /// Returns the first line of a file.
    fn line(&self, name: &str) -> Option<String> {
        let text = fs::read(self.folder.join(name)).ok()?;
        Some(String::from_utf8_lossy(&text).lines().next()?.trim_end().to_owned())
    }

    fn kind(&self) -> Option<StepKind> {
        let steps = [
            ("MERGE_HEAD", StepKind::Merge),
            ("rebase-merge", StepKind::Rebase),
            ("rebase-apply/applying", StepKind::Mails),
            ("rebase-apply", StepKind::Rebase),
            ("CHERRY_PICK_HEAD", StepKind::CherryPick),
            ("REVERT_HEAD", StepKind::Revert),
        ];
        let own = steps.into_iter().find(|(name, _)| self.has(name)).map(|(_, kind)| kind);
        // After a commit of the user, only the list of the other commits is left.
        own.or_else(|| {
            let is_revert = self.line("sequencer/todo")?.starts_with("revert ");
            Some(if is_revert { StepKind::Revert } else { StepKind::CherryPick })
        })
    }

    fn rebase(&self) -> Stopped {
        let is_new = self.folder.join("rebase-merge").exists();
        let (folder, now, all) = if is_new {
            ("rebase-merge", "msgnum", "end")
        } else {
            ("rebase-apply", "next", "last")
        };
        let own = |name: &str| self.line(&format!("{folder}/{name}"));
        let number = |name: &str| own(name)?.parse().ok();
        let branch = own("head-name");
        let branch = branch.and_then(|name| Some(name.strip_prefix("refs/heads/")?.to_owned()));
        Stopped {
            kind: StepKind::Rebase,
            other: own("onto").map(|onto| self.look.name_of(&onto)),
            branch,
            commit: self.look.commit_line("REBASE_HEAD"),
            progress: number(now).zip(number(all)),
        }
    }
}

impl Look {
    fn state(&self) -> Option<State<'_>> {
        let folder = self.git(&["rev-parse", "--absolute-git-dir"]).ok()?;
        let folder = Path::new(folder.strip_suffix('\n').unwrap_or(&folder)).to_owned();
        Some(State { look: self, folder })
    }

    pub fn stopped_kind(&self) -> Option<StepKind> {
        self.state()?.kind()
    }

    /// Returns the step that has stopped before its end.
    pub fn stopped(&self) -> Option<Stopped> {
        let state = self.state()?;
        let kind = state.kind()?;
        let own = Stopped { kind, other: None, branch: None, commit: None, progress: None };
        Some(match kind {
            StepKind::Merge => {
                Stopped { other: state.line("MERGE_HEAD").map(|other| self.name_of(&other)), ..own }
            }
            StepKind::Rebase => state.rebase(),
            StepKind::CherryPick => Stopped { commit: self.commit_line("CHERRY_PICK_HEAD"), ..own },
            StepKind::Revert => Stopped { commit: self.commit_line("REVERT_HEAD"), ..own },
            StepKind::Mails => {
                let number = |name: &str| state.line(&format!("rebase-apply/{name}"))?.parse().ok();
                Stopped { progress: number("next").zip(number("last")), ..own }
            }
        })
    }

    /// Returns the name of a branch at a commit, or the abbreviated hash.
    fn name_of(&self, commit: &str) -> String {
        let format = "--format=%(refname:short)%00%(symref)";
        let at = format!("--points-at={commit}");
        let list = self.git(&["for-each-ref", &at, format, "refs/heads", "refs/remotes"]);
        // `origin/HEAD` only stands for another branch.
        let name = list.unwrap_or_default();
        if let Some(name) = name.lines().find_map(|line| line.strip_suffix('\0')) {
            return name.to_owned();
        }
        let short = self.git(&["rev-parse", "--short", commit]);
        short.map_or_else(|_| commit.to_owned(), |short| short.trim_end().to_owned())
    }
}

/// Continues or aborts a stopped step. `own` is the state that the window shows. Before Git discards
/// changes, this writes a copy of them, and returns it for the undo.
pub fn resume(
    look: &Look,
    own: &Stopped,
    how: StopAct,
    stores: &Stores,
) -> Result<(Resumed, Option<Discard>), Problem> {
    if look.stopped().as_ref() != Some(own) {
        return Err(Problem::Outdated);
    }
    let entries = look.entries().map_err(Problem::System)?;
    let (option, what) = match how {
        StopAct::Continue => {
            check_continue(own, &entries)?;
            ("--continue", "Not continued")
        }
        StopAct::Skip => ("--skip", "Not skipped"),
        StopAct::Abort => ("--abort", "Not aborted"),
    };
    if own.kind == StepKind::Merge && how != StopAct::Abort {
        return Err(Problem::BadChange);
    }
    let mut kept = None;
    if how != StopAct::Continue {
        losses::check(look, own.kind, &entries)?;
        kept = losses::keep(look, own.kind, &entries, stores).map_err(|problem| match problem {
            Problem::System(text) => {
                let text = format!("{what}, because a copy of the changes is not possible: {text}");
                Problem::System(text)
            }
            other => other,
        })?;
    }
    let result = act(look, what, &[own.kind.name(), option]);
    let now = look.entries().map_err(Problem::System)?;
    if let Err(problem) = &result
        && now == entries
        && look.stopped().as_ref() == Some(own)
    {
        // Git has changed nothing, so an undo would only fail.
        if let Some(id) = kept {
            stores.discarded.delete(&id);
        }
        return Err(problem.clone());
    }
    let paths = with_conflicts(now);
    let done = match result {
        Err(problem) if paths.is_empty() || how == StopAct::Abort => return Err(problem),
        Err(_) => Resumed::Conflicts { paths },
        Ok(()) if look.stopped_kind().is_some() => Resumed::Stopped,
        Ok(()) => Resumed::Finished,
    };
    let kept = kept.map(|id| losses::after(look, id, stores)).transpose()?;
    Ok((done, kept.flatten()))
}

/// Returns the names of some files for an error message, or `None` without any.
fn names<'a>(entries: impl Iterator<Item = &'a Entry>) -> Option<String> {
    let own: Vec<_> = entries.map(|own| &own.path).collect();
    (!own.is_empty()).then(|| list_of(own))
}

/// Checks that no file has a conflict.
pub fn check_conflicts(entries: &[Entry]) -> Result<(), Problem> {
    let with = |marks: bool| {
        let is_own = |own: &&Entry| own.state == ChangeState::Conflict { has_marks: marks };
        names(entries.iter().filter(is_own))
    };
    if let Some(names) = with(true) {
        return refuse(format!("Solve the conflicts in {names} first"));
    }
    match with(false) {
        // Git knows only after `git add` that a conflict is solved.
        Some(names) => refuse(format!("The conflicts in {names} are not staged yet")),
        None => Ok(()),
    }
}

fn check_continue(own: &Stopped, entries: &[Entry]) -> Result<(), Problem> {
    check_conflicts(entries)?;
    let unstaged = names(entries.iter().filter(|own| own.area == Area::Unstaged));
    if let Some(names) = unstaged.filter(|_| own.kind == StepKind::Rebase) {
        return refuse(format!("Stage or discard the changes in {names} first"));
    }
    // A rebase leaves an empty commit out by itself.
    let is_pick = matches!(own.kind, StepKind::CherryPick | StepKind::Revert);
    let is_empty = !entries.iter().any(|own| own.area == Area::Staged);
    if is_pick && own.commit.is_some() && is_empty {
        return refuse("Nothing is staged, so the commit would be empty. r s skips it");
    }
    Ok(())
}

/// Returns the files with conflicts.
pub fn conflicts(look: &Look) -> Result<Vec<String>, Problem> {
    look.entries().map(with_conflicts).map_err(Problem::System)
}

fn with_conflicts(entries: Vec<Entry>) -> Vec<String> {
    let own = entries.into_iter().filter(|own| matches!(own.state, ChangeState::Conflict { .. }));
    own.map(|own| own.path).collect()
}
