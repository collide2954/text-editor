//! Adds the commits of another branch to the current one.
//!
//! Git overwrites ignored files without a message, and it lists the files in the way only in many lines.
//! So the checks come first here, and nothing changes if one of them fails.

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::fs;

use text_editor_protocol::{Area, ChangeState, Combination, Combine, Combined, Problem};

use super::look::{Entry, Look};
use super::{command, not_done};

fn refuse<T>(reason: impl Into<String>) -> Result<T, Problem> {
    Err(Problem::System(reason.into()))
}

impl Look {
    /// Returns the name of a step that has stopped before its end, such as a merge with conflicts.
    pub fn stopped_step(&self) -> Option<&'static str> {
        let steps = [
            ("MERGE_HEAD", "merge"),
            ("rebase-merge", "rebase"),
            ("rebase-apply", "rebase"),
            ("CHERRY_PICK_HEAD", "cherry-pick"),
            ("REVERT_HEAD", "revert"),
        ];
        let is_there = |name: &str| self.own_file(name).is_some_and(|path| path.exists());
        steps.into_iter().find(|(name, _)| is_there(name)).map(|(_, step)| step)
    }
}

/// Moves the current branch forward, or merges or rebases it.
pub fn combine(look: &Look, own: &Combination) -> Result<Combined, Problem> {
    if let Some(step) = look.stopped_step() {
        return refuse(format!("Finish the {step} first"));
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
    check_place(look, base.trim_end(), &own.other, &entries)?;
    if ahead == 0 {
        forward(look, &own.other)?;
        return Ok(Combined::Forward { commits: behind });
    }
    match own.how.or_else(|| setting(look, &own.branch)) {
        None => Ok(Combined::Undecided { own: ahead, commits: behind }),
        Some(Combine::Merge) => merge(look, own, &entries, behind),
        Some(Combine::Rebase) => {
            rebase(look, own, &entries)?;
            Ok(Combined::Rebased { own: ahead, commits: behind })
        }
    }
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
    let empty = look.git(&["hash-object", "-t", "tree", "--stdin"]).map_err(Problem::System)?;
    check_place(look, empty.trim_end(), &own.other, entries)?;
    let count = look.git(&["rev-list", "--count", &own.other, "--"]).map_err(Problem::System)?;
    forward(look, &own.other)?;
    Ok(Combined::Forward { commits: count.trim_end().parse().unwrap_or_default() })
}

fn forward(look: &Look, other: &str) -> Result<(), Problem> {
    let options = ["--quiet", "--ff-only", "--no-autostash", "--no-overwrite-ignore"];
    run(look, "Not pulled", &[&["merge"], &options[..], &[other]].concat())
}

fn merge(
    look: &Look,
    own: &Combination,
    entries: &[Entry],
    commits: u64,
) -> Result<Combined, Problem> {
    if let Some(names) = names(entries, |area| area == Area::Staged) {
        return refuse(format!(
            "Commit {names} first, because a merge would commit the staged changes too"
        ));
    }
    let into = if ["main", "master"].contains(&&*own.branch) {
        String::new()
    } else {
        format!(" into {}", own.branch)
    };
    let message = format!("Merge remote-tracking branch '{}'{into}", own.from);
    let options = ["--quiet", "--no-edit", "--ff", "--commit", "--no-squash", "--no-autostash"];
    let arguments = [&["merge"], &options[..], &["-m", &message, &own.other]].concat();
    // After a hook has refused the commit, the merge stays open.
    let Err(problem) = run(look, "Not merged yet", &arguments) else {
        return Ok(Combined::Merged { commits });
    };
    let paths = conflicts(look)?;
    if paths.is_empty() { Err(problem) } else { Ok(Combined::Conflicts { paths }) }
}

/// Moves the own commits after the other ones. If they do not fit, everything stays as it is.
fn rebase(look: &Look, own: &Combination, entries: &[Entry]) -> Result<(), Problem> {
    if let Some(names) = names(entries, |area| area != Area::Untracked) {
        return refuse(format!("Commit or discard the changes in {names} first, before a rebase"));
    }
    let value = pull_setting(look, &own.branch);
    let keeps_merges = value.is_some_and(|value| ["merges", "m"].contains(&&*value));
    let mut arguments = vec!["rebase", "--quiet", "--no-autostash", "--no-autosquash"];
    arguments.extend(keeps_merges.then_some("--rebase-merges"));
    arguments.push(&own.other);
    let Err(problem) = run(look, "Not rebased", &arguments) else { return Ok(()) };
    let paths = conflicts(look)?;
    if look.stopped_step().is_some() {
        run(look, "The rebase is still open", &["rebase", "--abort"])?;
    }
    if paths.is_empty() {
        return Err(problem);
    }
    let names = list(&paths);
    let reason = format!("The commits of {} conflict with {} in {names}", own.branch, own.from);
    refuse(format!("{reason}, so nothing has changed"))
}

/// Runs a command with the hooks and filters of the repository, but without an editor. An error message
/// starts with `what`.
fn run(look: &Look, what: &str, arguments: &[&str]) -> Result<(), Problem> {
    let mut git = command(&look.top);
    git.args(arguments).envs([("GIT_EDITOR", ":"), ("GIT_SEQUENCE_EDITOR", ":")]);
    let output = git.output();
    let output =
        output.map_err(|error| Problem::System(format!("Could not start Git: {error}")))?;
    if output.status.success() { Ok(()) } else { Err(not_done(what, &output)) }
}

fn conflicts(look: &Look) -> Result<Vec<String>, Problem> {
    let entries = look.entries().map_err(Problem::System)?;
    let conflicts =
        entries.into_iter().filter(|entry| matches!(entry.state, ChangeState::Conflict { .. }));
    Ok(conflicts.map(|entry| entry.path).collect())
}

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

/// Checks that no file which the other version changes has changes of the user, and that no file outside
/// of Git is in the place of a new one.
fn check_place(look: &Look, base: &str, other: &str, entries: &[Entry]) -> Result<(), Problem> {
    let arguments = ["diff-tree", "-r", "-z", "--name-status", "--no-renames", base, other, "--"];
    let list = look.git(&arguments).map_err(Problem::System)?;
    let mut parts = list.split_terminator('\0');
    let mut changes = Vec::new();
    while let (Some(sign), Some(path)) = (parts.next(), parts.next()) {
        changes.push((sign, path));
    }
    let ignores_case = look.git(&["config", "--type=bool", "--get", "core.ignorecase"]);
    let ignores_case = ignores_case.is_ok_and(|value| value.trim_end() == "true");
    let coming = Paths::new(ignores_case, changes.iter().map(|(_, path)| *path));
    let is_changed = |entry: &&Entry| {
        entry.area != Area::Untracked && entry.paths().any(|path| coming.contains(path))
    };
    let own: BTreeSet<_> = entries.iter().filter(is_changed).map(|own| &own.path).collect();
    if !own.is_empty() {
        let names = list_of(own);
        let act = format!("Commit or discard your changes in {names} first");
        return refuse(format!("{act}, because the new commits change the same files"));
    }
    let tracked = look.git(&["ls-files", "-z"]).map_err(Problem::System)?;
    let tracked = Paths::new(ignores_case, tracked.split_terminator('\0'));
    let coming = changes.iter().filter(|(sign, _)| *sign != "D").map(|(_, path)| *path);
    let in_way: BTreeSet<_> = coming.filter_map(|path| in_way(look, path, &tracked)).collect();
    if in_way.is_empty() {
        return Ok(());
    }
    let it = if in_way.len() == 1 { "it" } else { "them" };
    let names = list_of(&in_way);
    refuse(format!("The new commits would overwrite the untracked {names}. Move {it} away first"))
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

/// Returns the names of the changed files in some areas, or `None` without any.
fn names(entries: &[Entry], is_wanted: impl Fn(Area) -> bool) -> Option<String> {
    let own: BTreeSet<_> =
        entries.iter().filter(|entry| is_wanted(entry.area)).map(|entry| &entry.path).collect();
    (!own.is_empty()).then(|| list_of(own))
}

fn list_of(names: impl IntoIterator<Item = impl AsRef<str>>) -> String {
    list(&names.into_iter().map(|name| name.as_ref().to_owned()).collect::<Vec<_>>())
}

/// Returns up to three names in words.
fn list(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [one, other] => format!("{one} and {other}"),
        [one, two, three] => format!("{one}, {two} and {three}"),
        [one, two, rest @ ..] => format!("{one}, {two} and {} other files", rest.len()),
    }
}
