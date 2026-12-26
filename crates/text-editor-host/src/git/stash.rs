//! The stash, which keeps changes beside the commits.

use text_editor_protocol::{Area, ChangeState, Problem, Stash, StashStep, Stashed};

use super::branches::commit;
use super::combine::conflicts;
use super::look::{Entry, Look};
use super::place::Coming;
use super::{act, list_of, refuse, run_with_output};

const FORMAT: &str = "--format=%H%x00%gs%x00%ct";

/// Returns the changes in the stash, with the newest first.
pub fn list(look: &Look) -> Result<Vec<Stash>, String> {
    if last(look).is_none() {
        return Ok(Vec::new());
    }
    let options = ["-z", "--walk-reflogs", "--no-show-signature", "--no-color", "--encoding=UTF-8"];
    let list = look.git(&[&["log"], &options[..], &[FORMAT, "refs/stash", "--"]].concat())?;
    let fields: Vec<_> = list.split('\0').collect();
    let own = |[id, title, time]: &[&str; 3]| Stash {
        id: (*id).to_owned(),
        title: (*title).to_owned(),
        time: time.parse().unwrap_or_default(),
    };
    Ok(fields.as_chunks().0.iter().map(own).collect())
}

fn last(look: &Look) -> Option<String> {
    look.git(&["rev-parse", "--verify", "--quiet", "refs/stash"]).ok()
}

/// Runs a step with the stash.
pub fn change(look: &Look, step: &StashStep) -> Result<Stashed, Problem> {
    match step {
        StashStep::Save { message, with_untracked } => {
            let own = save(look, message, *with_untracked)?;
            Ok(own.map_or(Stashed::Nothing, Stashed::Saved))
        }
        StashStep::Apply { id, drops } => apply(look, id, *drops),
        StashStep::Drop { id } => drop(look, id).map(Stashed::Dropped),
        StashStep::Restore(own) => {
            let is_hash = own.id.len() >= 40 && own.id.bytes().all(|byte| byte.is_ascii_hexdigit());
            if !is_hash {
                return Err(Problem::BadChange);
            }
            if commit(look, &own.id).is_err() {
                return refuse("Git no longer has these changes");
            }
            let options = ["stash", "store", "--quiet", "--message", &own.title, &own.id];
            act(look, "Not restored", &options)?;
            Ok(Stashed::Restored)
        }
    }
}

/// Moves all changes in tracked files into the stash, and the untracked files on request. Returns `None`
/// if Git found nothing to move.
pub fn save(look: &Look, message: &str, with_untracked: bool) -> Result<Option<Stash>, Problem> {
    // A rebase keeps its state in another place, so the stash does not end it.
    if let Some(step) = look.stopped_step().filter(|step| *step != "rebase") {
        return refuse(format!("Finish the {step} first"));
    }
    if let (branch, None) = look.current() {
        return refuse(format!("{} does not have a commit yet", branch.unwrap_or_default()));
    }
    let entries = look.entries().map_err(Problem::System)?;
    check_conflicts(&entries)?;
    // `git add --intent-to-add` adds only the name of a new file, and the stash then fails.
    let is_name = |own: &&Entry| (own.area, &own.state) == (Area::Unstaged, &ChangeState::New);
    let names: Vec<_> = entries.iter().filter(is_name).map(|own| &own.path).collect();
    if !names.is_empty() {
        let names = list_of(names);
        return refuse(format!("Stage the text of {names} first, because only the name is staged"));
    }
    let mut arguments = vec!["stash", "push", "--quiet"];
    arguments.extend(with_untracked.then_some("--include-untracked"));
    if !message.is_empty() {
        arguments.extend(["--message", message]);
    }
    let before = last(look);
    act(look, "Not stashed", &arguments)?;
    if last(look) == before {
        return Ok(None);
    }
    Ok(list(look).map_err(Problem::System)?.into_iter().next())
}

fn check_conflicts(entries: &[Entry]) -> Result<(), Problem> {
    let is_conflict = |own: &&Entry| matches!(own.state, ChangeState::Conflict { .. });
    let own: Vec<_> = entries.iter().filter(is_conflict).map(|own| &own.path).collect();
    if own.is_empty() {
        return Ok(());
    }
    refuse(format!("Solve the conflicts in {} first", list_of(own)))
}

/// Returns the index of some changes in the stash.
fn place(look: &Look, id: &str) -> Result<(usize, Stash), Problem> {
    let list = list(look).map_err(Problem::System)?;
    list.into_iter().enumerate().find(|(_, own)| own.id == id).ok_or(Problem::Outdated)
}

/// Adds changes in the stash to the files. Git restores untracked files only after the other ones, so the
/// checks for both come first.
fn apply(look: &Look, id: &str, drops: bool) -> Result<Stashed, Problem> {
    place(look, id)?;
    let entries = look.entries().map_err(Problem::System)?;
    check_conflicts(&entries)?;
    let coming = Coming::new(look, Some(&format!("{id}^1")), id)?;
    // Git combines the changes with the staged ones in the same files, but not together with `--index`.
    let is_beside_staged = coming.changed(&entries).is_empty();
    let unstaged: Vec<_> = entries.into_iter().filter(|own| own.area == Area::Unstaged).collect();
    let changed = coming.changed(&unstaged);
    if !changed.is_empty() {
        let names = list_of(&changed);
        return refuse(format!(
            "Commit or discard your changes in {names} first, because the stash changes the same files"
        ));
    }
    coming.check(look, "The stash")?;
    let untracked = format!("{id}^3");
    if commit(look, &untracked).is_ok() {
        Coming::new(look, None, &untracked)?.check_all(look, "The stash")?;
    }
    let has_index = is_beside_staged && fits_index(look, id).map_err(Problem::System)?;
    let index = if has_index { "--index" } else { "--no-index" };
    if let Err(problem) = act(look, "Not applied", &["stash", "apply", "--quiet", index, id]) {
        let paths = conflicts(look)?;
        return if paths.is_empty() { Err(problem) } else { Ok(Stashed::Conflicts { paths }) };
    }
    if drops {
        drop(look, id)?;
    }
    Ok(Stashed::Applied)
}

/// Whether the staged changes in the stash still fit into the index.
fn fits_index(look: &Look, id: &str) -> Result<bool, String> {
    let mut git = look.command();
    git.args(["diff-tree", "-p", "--binary", &format!("{id}^1"), &format!("{id}^2"), "--"]);
    let patch = git.output().map_err(|error| format!("Could not start Git: {error}"))?.stdout;
    if patch.is_empty() {
        return Ok(false);
    }
    let mut git = look.command();
    git.args(["apply", "--cached", "--check"]);
    Ok(run_with_output(&mut git, patch)?.status.success())
}

fn drop(look: &Look, id: &str) -> Result<Stash, Problem> {
    let (index, own) = place(look, id)?;
    act(look, "Not dropped", &["stash", "drop", "--quiet", &format!("stash@{{{index}}}")])?;
    Ok(own)
}

/// Moves the last changes in the stash back into the files and the index.
pub fn pop(look: &Look) -> Result<(), Problem> {
    act(look, "Your changes stay in the stash", &["stash", "pop", "--quiet", "--index"])
}
