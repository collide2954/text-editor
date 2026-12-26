//! Prepares a commit and makes it.

use std::fs;

use text_editor_protocol::{Area, ChangeState, ChangedFile, CommitContent, Draft, Problem};

use super::look::{Diffs, Look, number};
use super::{command, git, run_with_output, said};

/// Returns what a commit would contain, with the start of its message.
pub fn draft(look: &Look, content: CommitContent) -> Result<Draft, Problem> {
    let (id, diffs) = compare(look, content)?;
    let area = if content == CommitContent::Tracked { Area::Unstaged } else { Area::Staged };
    let files = diffs.files.iter().map(|file| ChangedFile {
        area,
        path: file.path.clone(),
        state: file.state.clone(),
        id: 0,
        diff: Some(file.diff()),
    });
    let is_amended = content == CommitContent::Amended;
    let message = if is_amended { last_message(look)? } else { prepared_message(look) };
    let pushed_to = if is_amended { pushed_to(look)? } else { None };
    Ok(Draft { message, id, pushed_to, files: files.collect() })
}

/// Makes a commit and returns its short hash with its title. The hooks of the repository run.
///
/// The error is the whole output of Git, because a hook explains in many lines what is wrong.
pub fn commit(
    look: &Look,
    content: CommitContent,
    id: u64,
    message: &str,
) -> Result<String, Problem> {
    if compare(look, content)?.0 != id {
        return Err(Problem::Outdated);
    }
    let mut git = command(&look.top);
    // A line that starts with `#` is a part of the message, because the editor adds no comments.
    git.args(["commit", "--quiet", "--cleanup=whitespace", "--file=-"]);
    match content {
        CommitContent::Staged => {}
        CommitContent::Tracked => _ = git.arg("--all"),
        CommitContent::Amended => _ = git.arg("--amend"),
    }
    let output = run_with_output(&mut git, message.into()).map_err(Problem::System)?;
    if !output.status.success() {
        return Err(Problem::System(said(&output)));
    }
    let last = look.git(&["log", "-1", "--no-show-signature", "--no-color", "--format=%h %s"]);
    last.map(|last| last.trim().to_owned()).map_err(Problem::System)
}

/// Returns the changes that a commit would contain, and a number for them and for the last commit.
fn compare(look: &Look, content: CommitContent) -> Result<(u64, Diffs), Problem> {
    let refuse = |text: &str| Err(Problem::System(text.into()));
    let entries = look.entries().map_err(Problem::System)?;
    if entries.iter().any(|entry| matches!(entry.state, ChangeState::Conflict { .. })) {
        return refuse("Solve the conflicts and stage their files first");
    }
    let last = look.git(&["rev-parse", "--verify", "--quiet", "HEAD"]).ok();
    let empty = look.git(&["hash-object", "-t", "tree", "--stdin"]);
    let empty = empty.map_err(Problem::System)?.trim().to_owned();
    let base = match (content, &last) {
        (CommitContent::Amended, None) => return refuse("There is no commit yet"),
        (CommitContent::Amended, Some(_)) => {
            if look.own_file("MERGE_HEAD").is_some_and(|file| file.exists()) {
                return refuse("The last commit cannot change during a merge");
            }
            let parent = look.git(&["rev-parse", "--verify", "--quiet", "HEAD^"]);
            parent.map_or(empty, |parent| parent.trim().to_owned())
        }
        (_, None) => empty,
        (_, Some(last)) => last.trim().to_owned(),
    };
    let arguments = ["--cached", &base];
    let arguments = &arguments[usize::from(content == CommitContent::Tracked)..];
    let diffs = look.diffs(arguments, &[]).map_err(Problem::System)?;
    Ok((number(&(content, last, diffs.id)), diffs))
}

fn last_message(look: &Look) -> Result<String, Problem> {
    let log = ["log", "-1", "--no-show-signature", "--no-color", "--format=%B"];
    let message = look.git(&log).map_err(Problem::System)?;
    Ok(message.trim_end().to_owned())
}

/// Returns the message that Git has prepared for a merge, or the template of the user. Comments are
/// for the editor that Git would start, so they are left out.
fn prepared_message(look: &Look) -> String {
    let template = || {
        let path = look.git(&["config", "--type=path", "--get", "commit.template"]).ok()?;
        let path = look.top.join(path.strip_suffix('\n').unwrap_or(&path));
        // Something else, such as a pipe, could keep the editor waiting forever.
        fs::metadata(&path).ok()?.is_file().then(|| fs::read(&path).ok()).flatten()
    };
    let own = |name: &str| fs::read(look.own_file(name)?).ok();
    let text = own("MERGE_MSG").or_else(|| own("SQUASH_MSG")).or_else(template);
    let strip = |text| {
        let mut git = command(&look.top);
        run_with_output(git.args(["stripspace", "--strip-comments"]), text)
    };
    let output = text.and_then(|text| strip(text).ok());
    output.map_or_else(String::new, |output| {
        String::from_utf8_lossy(&output.stdout).trim_end().to_owned()
    })
}

/// Returns a branch on a server that has the last commit.
fn pushed_to(look: &Look) -> Result<Option<String>, Problem> {
    let format = "--format=%(refname:short)%00%(symref)";
    let list =
        git(&look.top, |git| git.args(["for-each-ref", "--contains=HEAD", format, "refs/remotes"]));
    let list = list.map_err(Problem::System)?;
    // `origin/HEAD` only stands for another branch.
    let mut names = list.lines().filter_map(|line| line.strip_suffix('\0'));
    Ok(names.next().map(str::to_owned))
}
