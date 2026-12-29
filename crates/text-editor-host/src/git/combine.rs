//! Adds the commits of another branch to the current one. The checks come first, and nothing changes if
//! one of them fails.

use std::collections::BTreeSet;

use text_editor_protocol::{Area, Combination, Combine, Combined, Problem};

use super::branches::commit;
use super::look::{Entry, Look};
use super::place::Coming;
use super::stopped::conflicts;
use super::{act, list, list_of, refuse};

/// Moves the current branch forward, or merges or rebases it.
pub fn combine(look: &Look, own: &Combination) -> Result<Combined, Problem> {
    if let Some(step) = look.stopped_kind() {
        return refuse(format!("Finish the {} first", step.name()));
    }
    if look.current() != (Some(own.branch.clone()), own.commit.clone()) {
        return Err(Problem::Outdated);
    }
    let is_commit = own.other.bytes().all(|byte| byte.is_ascii_hexdigit());
    let kind = look.git(&["cat-file", "-t", &own.other]).unwrap_or_default();
    if !is_commit || kind.trim_end() != "commit" {
        return Err(Problem::BadChange);
    }
    let entries = look.entries().map_err(Problem::System)?;
    let Some(commit) = &own.commit else { return start(look, own, &entries) };
    let distance = look.distance(commit, &own.other);
    let (ahead, behind) = distance.ok_or(Problem::Outdated)?;
    if behind == 0 {
        return Ok(Combined::Nothing);
    }
    let Ok(base) = look.git(&["merge-base", commit, &own.other]) else {
        return refuse(format!("{} and {} do not have a common commit", own.branch, own.from));
    };
    let base = base.trim_end();
    check_place(look, Some(base), &own.other, &entries)?;
    if ahead == 0 {
        forward(look, &own.other)?;
        return Ok(Combined::Forward { commits: behind });
    }
    match own.how.or_else(|| setting(look, &own.branch)) {
        None => Ok(Combined::Undecided { own: ahead, commits: behind }),
        Some(Combine::Merge) => merge(look, own, commit, &entries, behind),
        Some(Combine::Rebase) => {
            let count = |tip| own_changes(look, &own.other, tip);
            let old = count(commit)?;
            let paths = rebase(look, own, base, commit, &entries)?;
            if !paths.is_empty() {
                return Ok(Combined::Conflicts { how: Combine::Rebase, paths });
            }
            let left_out = old.saturating_sub(count("HEAD")?);
            let ahead = look.distance("HEAD", &own.other).map_or(ahead, |(ahead, _)| ahead);
            Ok(Combined::Rebased { own: ahead, left_out, commits: behind })
        }
    }
}

/// Counts the commits of a branch that another one does not have. A rebase can end a merge without a
/// loss, so merges do not count.
fn own_changes(look: &Look, other: &str, tip: &str) -> Result<u64, Problem> {
    let range = format!("{other}..{tip}");
    let count = look.git(&["rev-list", "--count", "--no-merges", &range, "--"]);
    Ok(count.map_err(Problem::System)?.trim_end().parse().unwrap_or_default())
}

/// Returns the kind of a pull from the settings of Git.
fn setting(look: &Look, branch: &str) -> Option<Combine> {
    let value = pull_setting(look, branch)?.to_ascii_lowercase();
    let is_off = ["false", "no", "off", "0"].contains(&&*value);
    Some(if is_off { Combine::Merge } else { Combine::Rebase })
}

fn pull_setting(look: &Look, branch: &str) -> Option<String> {
    let own = look.setting(&format!("branch.{branch}.rebase"));
    own.or_else(|| {
        let value = look.git(&["config", "--show-scope", "--get", "pull.rebase"]).ok()?;
        let (scope, value) = value.trim_end().split_once('\t')?;
        // The installer of Git for Windows sets a merge for the whole computer, so that is not a
        // decision of the user.
        (scope != "system").then(|| value.to_owned())
    })
}

/// Moves a branch without a commit to the first one.
fn start(look: &Look, own: &Combination, entries: &[Entry]) -> Result<Combined, Problem> {
    if let Some(names) = names(entries, |area| area == Area::Staged) {
        return refuse(format!(
            "Take {names} out of the staged changes first, before the first commit"
        ));
    }
    check_place(look, None, &own.other, entries)?;
    let count = look.git(&["rev-list", "--count", &own.other, "--"]).map_err(Problem::System)?;
    forward(look, &own.other)?;
    Ok(Combined::Forward { commits: count.trim_end().parse().unwrap_or_default() })
}

fn forward(look: &Look, other: &str) -> Result<(), Problem> {
    let options = ["--quiet", "--ff-only", "--no-autostash", "--no-overwrite-ignore"];
    act(look, "Not pulled", &[&["merge"], &options[..], &[other]].concat())
}

fn merge(
    look: &Look,
    own: &Combination,
    tip: &str,
    entries: &[Entry],
    commits: u64,
) -> Result<Combined, Problem> {
    if let Some(names) = names(entries, |area| area == Area::Staged) {
        return refuse(format!(
            "Commit {names} first, because a merge would commit the staged changes too"
        ));
    }
    let setting = check_result(look, tip, &own.other, "The merge")?;
    let into = if ["main", "master"].contains(&&*own.branch) {
        String::new()
    } else {
        format!(" into {}", own.branch)
    };
    let message = format!("Merge remote-tracking branch '{}'{into}", own.from);
    let options = ["--quiet", "--no-edit", "--ff", "--commit", "--no-squash", "--no-autostash"];
    // Git writes this name above its version of a conflict.
    let is_name = !own.from.starts_with('-')
        && commit(look, &own.from).is_ok_and(|commit| commit == own.other);
    let other = if is_name { &own.from } else { &own.other };
    let arguments = [setting, &["merge"], &options[..], &["-m", &message, other]].concat();
    // After a hook has refused the commit, the merge stays open.
    let Err(problem) = act(look, "Not merged yet", &arguments) else {
        return Ok(Combined::Merged { commits });
    };
    let paths = conflicts(look)?;
    if paths.is_empty() {
        return Err(problem);
    }
    Ok(Combined::Conflicts { how: Combine::Merge, paths })
}

/// Moves the own commits after the other ones. If one of them does not fit, the rebase stops there, and
/// this returns the files with conflicts.
fn rebase(
    look: &Look,
    own: &Combination,
    base: &str,
    tip: &str,
    entries: &[Entry],
) -> Result<Vec<String>, Problem> {
    if let Some(names) = names(entries, |area| area != Area::Untracked) {
        return refuse(format!("Commit or discard the changes in {names} first, before a rebase"));
    }
    // Git writes the version of the other side and then each own commit again.
    Coming::on_the_way(look, base, tip)?.check(look, "The rebase")?;
    let mut arguments = check_result(look, tip, &own.other, "The rebase")?.to_vec();
    let value = pull_setting(look, &own.branch);
    let keeps_merges = value.is_some_and(|value| ["merges", "m"].contains(&&*value));
    arguments.extend(["rebase", "--quiet", "--no-autostash", "--no-autosquash"]);
    arguments.extend(keeps_merges.then_some("--rebase-merges"));
    arguments.push(&own.other);
    let Err(problem) = act(look, "Not rebased", &arguments) else { return Ok(Vec::new()) };
    let paths = conflicts(look)?;
    if !paths.is_empty() {
        return Ok(paths);
    }
    match problem {
        Problem::GitFailed { reason, output, is_clear } if look.stopped_kind().is_some() => {
            let reason = reason.replacen("Not rebased", "Not rebased yet", 1);
            Err(Problem::GitFailed { reason, output, is_clear })
        }
        problem => Err(problem),
    }
}

/// Checks that no file which the other version changes has changes of the user, and that no file outside
/// of Git is in the place of a new one.
fn check_place(
    look: &Look,
    base: Option<&str>,
    other: &str,
    entries: &[Entry],
) -> Result<(), Problem> {
    let coming = Coming::new(look, base, other)?;
    let own = coming.changed(entries);
    if own.is_empty() {
        return coming.check(look, "The new commits");
    }
    let act = format!("Commit or discard your changes in {} first", list(&own));
    refuse(format!("{act}, because the new commits change the same files"))
}

/// Checks that no file outside of Git is in the place of a file that Git moves into a renamed folder.
/// Returns a setting for the Git command, which turns such moves off if Git cannot tell them before.
fn check_result(
    look: &Look,
    tip: &str,
    other: &str,
    what: &str,
) -> Result<&'static [&'static str], Problem> {
    let Some(coming) = Coming::merged(look, tip, other)? else {
        return Ok(&["-c", "merge.directoryRenames=false"]);
    };
    coming.check(look, what).map(|()| &[][..])
}

/// Returns the names of the changed files in some areas, or `None` without any.
fn names(entries: &[Entry], is_wanted: impl Fn(Area) -> bool) -> Option<String> {
    let own: BTreeSet<_> =
        entries.iter().filter(|entry| is_wanted(entry.area)).map(|entry| &entry.path).collect();
    (!own.is_empty()).then(|| list_of(own))
}
