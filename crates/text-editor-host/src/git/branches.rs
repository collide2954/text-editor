//! The list of the branches, and the steps that switch, create, rename and delete them.

use text_editor_protocol::{
    Area, Branch, Branched, Branches, ChangeState, DeletedBranch, GitStep, Problem, Start, Switch,
};

use super::look::{Entry, Look};
use super::place::Coming;
use super::remotes::split;

use super::{act, command, list as named, refuse, stash};

/// The folders of the references that Git keeps for its own branches, and for the ones on servers.
const LOCAL: &str = "refs/heads/";
const REMOTE: &str = "refs/remotes/";

/// Returns the branches, with the last current one first.
pub fn list(look: &Look) -> Result<Branches, String> {
    let (current, commit) = look.current();
    let format = "--format=%(refname)%00%(objectname)%00%(symref)%00%(upstream:short)%00\
                  %(contents:subject)";
    let list = look.git(&["for-each-ref", "--sort=-committerdate", format, LOCAL, REMOTE])?;
    let remotes = look.remotes(None)?;
    let branch = |line: &str| {
        let parts: Vec<_> = line.splitn(5, '\0').collect();
        let [name, commit, symref, upstream, title] = parts[..] else { return None };
        let remote = name.strip_prefix(REMOTE);
        // Without its remote, a branch is only a rest.
        let server = remote.and_then(|name| split(&remotes, name));

        // `origin/HEAD` only stands for another branch.
        let is_own = symref.is_empty() && remote.is_some() == server.is_some();
        is_own.then_some(Branch {
            name: remote.or_else(|| name.strip_prefix(LOCAL))?.to_owned(),
            server,
            commit: commit.to_owned(),
            title: title.to_owned(),
            upstream: (!upstream.is_empty()).then(|| upstream.to_owned()),
        })
    };
    let mut list: Vec<_> = list.lines().filter_map(branch).collect();
    let previous = look.git(&["rev-parse", "--symbolic-full-name", "@{-1}"]).unwrap_or_default();
    let previous = previous.trim_end().strip_prefix(LOCAL);
    list.sort_by_key(|own| (own.server.is_some(), Some(own.name.as_str()) != previous));
    Ok(Branches { current, commit, list })
}

/// Runs a step that changes a branch.
pub fn change(look: &Look, step: &GitStep) -> Result<Branched, Problem> {
    match step {
        GitStep::Switch(own) => switch(look, own),
        GitStep::CreateBranch { name, start } => {
            check_new(look, name, None)?;
            let start = Origin::new(look, start)?;
            act(look, "Not created", &[&["branch"], start.follows, &[name, &start.name]].concat())?;
            Ok(Branched::Done)
        }
        GitStep::RenameBranch { from, to } => {
            tip(look, from)?;
            check_new(look, to, Some(from))?;
            act(look, "Not renamed", &["branch", "--move", from, to])?;
            Ok(Branched::Done)
        }
        GitStep::DeleteBranch { name, commit, is_sure } => delete(look, name, commit, *is_sure),
        GitStep::RestoreBranch(own) => restore(look, own),
        _ => Err(Problem::BadChange),
    }
}

/// The start of a new branch, for Git.
struct Origin {
    /// The full name of a branch, or the hash of a commit.
    name: String,
    commit: String,
    follows: &'static [&'static str],
}

impl Origin {
    fn new(look: &Look, start: &Start) -> Result<Self, Problem> {
        let (name, follows) = match start {
            Start::Branch(name) => (format!("{LOCAL}{name}"), false),
            Start::Remote { name, follows } => (format!("{REMOTE}{name}"), *follows),
            Start::Commit(hash) => (hash.clone(), false),
        };
        let is_hash = name.len() >= 40 && name.bytes().all(|byte| byte.is_ascii_hexdigit());
        if matches!(start, Start::Commit(_)) != is_hash {
            return Err(Problem::BadChange);
        }
        let commit = commit(look, &name)?;
        Ok(Self { name, commit, follows: if follows { &["--track"] } else { &[] } })
    }
}

/// Returns the hash of a commit from its hash or from the full name of a reference.
pub fn commit(look: &Look, name: &str) -> Result<String, Problem> {
    let commit = look.git(&["rev-parse", "--verify", "--quiet", &format!("{name}^{{commit}}")]);
    commit.map(|commit| commit.trim_end().to_owned()).map_err(|_| Problem::Outdated)
}

/// Returns the last commit of a local branch.
fn tip(look: &Look, name: &str) -> Result<String, Problem> {
    commit(look, &format!("{LOCAL}{name}"))
}

/// Checks the name of a new branch. `old` is the branch that gets this name.
fn check_new(look: &Look, name: &str, old: Option<&str>) -> Result<(), Problem> {
    let is_valid = look.git(&["check-ref-format", &format!("{LOCAL}{name}")]).is_ok();
    if !is_valid || name.starts_with('-') || name == "HEAD" {
        return refuse(format!("\"{name}\" is not a valid name for a branch"));
    }
    let list =
        look.git(&["for-each-ref", "--format=%(refname)", LOCAL]).map_err(Problem::System)?;
    let others = list.lines().filter_map(|other| other.strip_prefix(LOCAL));
    for other in others.filter(|other| Some(*other) != old) {
        if other == name {
            return refuse(format!("There is a branch {name} already"));
        }
        // Each name is a path, so one of the two would be a file and a folder.
        let is_inside = |one: &str, other: &str| {
            one.strip_prefix(other).is_some_and(|rest| rest.starts_with('/'))
        };
        if is_inside(name, other) || is_inside(other, name) {
            return refuse(format!("Git cannot have {name} beside the branch {other}"));
        }
    }
    Ok(())
}

/// Checks that a branch is not the current one of another folder with the same repository.
fn check_folders(look: &Look, name: &str) -> Result<(), Problem> {
    let format = ["for-each-ref", "--format=%(worktreepath)", &format!("{LOCAL}{name}")];
    let folder = look.git(&format).map_err(Problem::System)?;
    let folder = folder.trim_end_matches('\n');
    if folder.is_empty() {
        return Ok(());
    }
    let reason = format!("{name} is the current branch of another folder");
    Err(Problem::GitFailed { output: format!("{reason}:\n\n{folder}"), reason, is_clear: false })
}

fn switch(look: &Look, own: &Switch) -> Result<Branched, Problem> {
    if let Some(step) = look.stopped_step() {
        return refuse(format!("Finish the {step} first"));
    }
    let to = own.to.as_str();
    let start = own.start.as_ref().map(|start| Origin::new(look, start)).transpose()?;
    let target = if let Some(start) = &start {
        check_new(look, to, None)?;
        start.commit.clone()
    } else {
        check_folders(look, to)?;
        tip(look, to)?
    };
    let (current, commit) = look.current();
    let is_stashed = commit.as_ref() != Some(&target)
        && match make_room(look, own, (current.as_deref(), commit.as_deref()), &target)? {
            Room::Free => false,
            Room::Stashed => true,
            Room::Taken(paths) => return Ok(Branched::InWay { paths }),
        };
    let mut arguments = vec!["switch", "--quiet", "--no-guess"];
    match &start {
        Some(start) => {
            arguments.extend(start.follows);
            arguments.extend(["--create", to, &start.name]);
        }
        None => arguments.push(to),
    }
    let Err(problem) = act(look, "Not switched", &arguments) else {
        return Ok(Branched::Switched { is_stashed });
    };
    if look.current().0.as_deref() == Some(to) {
        return Err(complaint(to, problem));
    }
    if is_stashed {
        stash::pop(look)?;
    }
    Err(problem)
}

/// Changes the error of a hook that runs after the switch.
fn complaint(to: &str, problem: Problem) -> Problem {
    let Problem::GitFailed { reason, output, is_clear } = problem else { return problem };
    let cause = reason.rsplit_once(" stopped it").map_or("", |(_, cause)| cause);
    let reason = format!("Switched to {to}, but a hook has failed{cause}");
    Problem::GitFailed { reason, output, is_clear }
}

/// Whether the files of another branch have room beside the changes of the user.
enum Room {
    Free,
    Stashed,
    Taken(Vec<String>),
}

fn make_room(
    look: &Look,
    own: &Switch,
    (current, commit): (Option<&str>, Option<&str>),
    target: &str,
) -> Result<Room, Problem> {
    let entries = look.entries().map_err(Problem::System)?;
    let conflicts = entries.iter().filter(|own| matches!(own.state, ChangeState::Conflict { .. }));
    let conflicts: Vec<_> = conflicts.map(|own| own.path.clone()).collect();
    if !conflicts.is_empty() {
        return refuse(format!("Solve the conflicts in {} first", named(&conflicts)));
    }
    let coming = Coming::new(look, commit, target)?;
    coming.check(look, &own.to)?;
    let is_tracked = |own: &Entry| own.area != Area::Untracked;
    let Some(commit) = commit else {
        // Without a commit, Git would replace the staged files.
        if entries.iter().any(is_tracked) {
            let current = current.unwrap_or_default();
            return refuse(format!(
                "Commit the staged changes first, because {current} does not have a commit yet"
            ));
        }
        return Ok(Room::Free);
    };
    let changed = coming.changed(&entries);
    if changed.is_empty() || carries(look, commit, target) {
        return Ok(Room::Free);
    }
    if !own.stashes {
        return Ok(Room::Taken(changed));
    }
    let message = format!("Changes before the switch to {}", own.to);
    let own = stash::save(look, &message, false)?;
    if own.is_some() { Ok(Room::Stashed) } else { Ok(Room::Taken(changed)) }
}

/// Whether Git can keep the changes in the index and in the files during a switch.
fn carries(look: &Look, from: &str, to: &str) -> bool {
    let succeeds = |arguments: &[&str]| {
        let output = command(&look.top).args(arguments).output();
        output.is_ok_and(|output| output.status.success())
    };
    // The check compares the times of the files with the index.
    succeeds(&["update-index", "-q", "--refresh"]);
    succeeds(&["read-tree", "--dry-run", "-m", "-u", from, to])
}

fn delete(look: &Look, name: &str, commit: &str, is_sure: bool) -> Result<Branched, Problem> {
    if tip(look, name)? != commit {
        return Err(Problem::Outdated);
    }
    if look.current().0.as_deref() == Some(name) {
        return refuse(format!("{name} is the current branch. Switch to another one first"));
    }
    check_folders(look, name)?;
    if !is_sure {
        let exclude = format!("--exclude={name}");
        let others = ["--not", &exclude, "--branches", "--remotes"];
        let count = look.git(&[&["rev-list", "--count", commit], &others[..]].concat());
        let commits = count.map_err(Problem::System)?.trim_end().parse().unwrap_or_default();
        if commits > 0 {
            return Ok(Branched::OnlyHere { commits });
        }
    }
    let settings = settings(look, name);
    act(look, "Not deleted", &["branch", "--quiet", "--delete", "--force", name])?;
    Ok(Branched::Deleted(DeletedBranch { name: name.into(), commit: commit.into(), settings }))
}

/// Whether a setting belongs to a branch, such as `branch.topic.remote`. The names of the branch and of
/// others can contain periods.
fn is_setting_of(name: &str, setting: &str) -> bool {
    let own = setting.strip_prefix("branch.").and_then(|own| own.strip_prefix(name));
    let key = own.and_then(|own| own.strip_prefix('.'));
    key.is_some_and(|key| !key.is_empty() && !key.contains('.'))
}

/// Returns the settings of a branch in the repository.
fn settings(look: &Look, name: &str) -> Vec<(String, String)> {
    let list = look.git(&["config", "--local", "--null", "--list"]).unwrap_or_default();
    let list = list.split_terminator('\0').map(|own| own.split_once('\n').unwrap_or((own, "true")));
    let own = list.filter(|(setting, _)| is_setting_of(name, setting));
    own.map(|(setting, value)| (setting.to_owned(), value.to_owned())).collect()
}

fn restore(look: &Look, own: &DeletedBranch) -> Result<Branched, Problem> {
    let DeletedBranch { name, commit, settings } = own;
    if !settings.iter().all(|(setting, _)| is_setting_of(name, setting)) {
        return Err(Problem::BadChange);
    }
    check_new(look, name, None)?;
    let origin = Origin::new(look, &Start::Commit(commit.clone()));
    let Ok(origin) = origin else {
        return refuse(format!("Git no longer has the commits of {name}"));
    };
    act(look, "Not restored", &["branch", "--no-track", name, &origin.name])?;
    for (setting, value) in settings {
        act(look, "Not all settings are back", &["config", "--local", "--add", setting, value])?;
    }
    Ok(Branched::Done)
}
