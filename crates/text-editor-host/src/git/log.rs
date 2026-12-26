//! The commits of a branch, and one commit with its changes.

use text_editor_protocol::{Area, ChangedFile, Commit, Committer, Log, Problem, WholeCommit};

use super::branches::commit;
use super::look::{DiffOfFile, Look};

/// The maximum number of commits that `*git*` lists of one side, as in Magit.
const LONGEST_SIDE: usize = 256;

/// The maximum number of commits in one answer.
const LONGEST_LOG: usize = 100_000;

/// The fields of a commit in a list. With `--decorate=full`, the names start with their folders.
const FORMAT: &str = "--format=%H%x00%h%x00%aN%x00%at%x00%D%x00%s";
const FIELDS: usize = 6;

/// Reads the fields of a commit.
fn read(fields: &[&str]) -> Option<Commit> {
    let &[id, short, author, time, names, title] = fields else { return None };
    // Another name only stands for a branch, such as `refs/remotes/origin/HEAD`.
    let name = |name: &str| {
        let name = name.strip_prefix("HEAD -> ").unwrap_or(name);
        let name = name.strip_prefix("tag: ").unwrap_or(name);
        let folders = ["refs/heads/", "refs/remotes/", "refs/tags/"];
        let name = folders.iter().find_map(|folder| name.strip_prefix(folder))?;
        (!name.ends_with("/HEAD")).then(|| name.to_owned())
    };
    Some(Commit {
        id: id.to_owned(),
        short: short.to_owned(),
        title: title.to_owned(),
        author: author.to_owned(),
        time: time.parse().unwrap_or_default(),
        names: names.split(", ").filter_map(name).collect(),
    })
}

/// Returns the last commits of a range.
fn commits(look: &Look, range: &str, count: usize) -> Result<Vec<Commit>, String> {
    let count = format!("--max-count={count}");
    let list = look.git(&[
        "log",
        "-z",
        "--no-show-signature",
        "--no-color",
        "--encoding=UTF-8",
        "--decorate=full",
        FORMAT,
        &count,
        range,
        "--",
    ])?;
    let fields: Vec<_> = list.split('\0').collect();
    Ok(fields.as_chunks::<FIELDS>().0.iter().filter_map(|fields| read(fields)).collect())
}

/// Returns the commits that only the current branch has, and the ones that only its upstream has.
pub fn sides(look: &Look, (ahead, behind): (u64, u64)) -> Result<[Vec<Commit>; 2], String> {
    let side = |count: u64, range: &str| {
        if count == 0 { Ok(Vec::new()) } else { commits(look, range, LONGEST_SIDE) }
    };
    Ok([side(ahead, "@{upstream}..HEAD")?, side(behind, "HEAD..@{upstream}")?])
}

/// Returns the last commits of the current branch.
pub fn log(look: &Look, count: usize) -> Result<Log, String> {
    let (branch, commit) = look.current();
    let count = count.min(LONGEST_LOG);
    let mut commits = match commit {
        // One more commit shows whether the branch has older ones.
        Some(commit) => commits(look, &commit, count + 1)?,
        None => Vec::new(),
    };
    let has_more = commits.len() > count;
    commits.truncate(count);
    Ok(Log { folder: look.project.folder.clone(), branch, commits, has_more })
}

/// Returns a commit with its message and its changes.
pub fn show(look: &Look, id: &str) -> Result<WholeCommit, Problem> {
    let (mut own, parents) = without_changes(look, id)?;
    let parents: Vec<_> = parents.iter().map(String::as_str).collect();
    own.files = changes(look, id, &parents).map_err(Problem::System)?;
    Ok(own)
}

/// Returns changes in the stash as a commit after the one that was the last then. The untracked files
/// are the last ones.
pub fn show_stash(look: &Look, id: &str) -> Result<WholeCommit, Problem> {
    let (mut own, parents) = without_changes(look, id)?;
    let [base, _, rest @ ..] = &*parents else { return Err(Problem::BadChange) };
    own.files = changes(look, id, &[base]).map_err(Problem::System)?;
    if let Some(untracked) = rest.first() {
        own.files.extend(changes(look, untracked, &[]).map_err(Problem::System)?);
    }
    own.parents.truncate(1);
    Ok(own)
}

/// Returns a commit with its message, and the hashes of its parents.
fn without_changes(look: &Look, id: &str) -> Result<(WholeCommit, Vec<String>), Problem> {
    if id.len() < 40 || !id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(Problem::BadChange);
    }
    commit(look, id)?;
    let format = format!("{FORMAT}%x00%P%x00%p%x00%aE%x00%cN%x00%cE%x00%ct%x00%B");
    let text = look.git(&[
        "log",
        "-z",
        "--max-count=1",
        "--no-show-signature",
        "--no-color",
        "--encoding=UTF-8",
        "--decorate=full",
        &format,
        id,
        "--",
    ]);
    let text = text.map_err(Problem::System)?;
    let fields: Vec<_> = text.splitn(FIELDS + 7, '\0').collect();
    let unknown = || Problem::System("Git shows the commit in an unknown form".into());
    let (own, rest) = fields.split_at_checked(FIELDS).ok_or_else(unknown)?;
    let own = read(own).ok_or_else(unknown)?;
    let &[all, parents, mail, name, other, time, message] = rest else { return Err(unknown()) };
    let time = time.parse().unwrap_or_default();
    let is_other = (name, other) != (own.author.as_str(), mail);
    let committer = Committer { name: name.to_owned(), mail: other.to_owned(), time };
    let whole = WholeCommit {
        mail: mail.to_owned(),
        committer: is_other.then_some(committer),
        parents: parents.split_whitespace().map(str::to_owned).collect(),
        message: message.trim_end_matches(['\0', '\n']).to_owned(),
        files: Vec::new(),
        commit: own,
    };
    Ok((whole, all.split_whitespace().map(str::to_owned).collect()))
}

/// Returns the changes of a commit. For a merge, these are only the ones that none of its parents has,
/// as in `git show`.
fn changes(look: &Look, id: &str, parents: &[&str]) -> Result<Vec<ChangedFile>, String> {
    let diffs = match parents {
        [] => {
            let nothing = look.git(&["hash-object", "-t", "tree", "--stdin"])?;
            look.diffs(&[nothing.trim_end(), id], &[])?
        }
        [parent] => look.diffs(&[parent, id], &[])?,
        parents => look.merge_diffs(id, parents)?,
    };
    let file = |own: &DiffOfFile| ChangedFile {
        area: Area::Staged,
        path: own.path.clone(),
        state: own.state.clone(),
        id: 0,
        diff: Some(own.diff()),
    };
    Ok(diffs.files.iter().map(file).collect())
}
