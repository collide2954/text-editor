//! The branch of a repository, its changed files and their diffs.
//!
//! A look never starts a program that the repository configures, such as a hook, a filter or a
//! command for diffs. It also does not write to the index.

use std::collections::{BTreeSet, hash_map::DefaultHasher};
use std::fs::{self, File};
use std::hash::{Hash, Hasher};
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::thread;

use text_editor_protocol::{
    Area, ChangeState, ChangedFile, Diff, LastCommit, Problem, Project, Repository, Upstream,
};

use super::patch::{FilePatch, quoted};
use super::{command, first_line, log, only_look, own_filters, stash};
use crate::files::system;
use crate::trusted::repository;

/// The maximum size in bytes of all diffs in one answer, and of the diff of one file.
const LONGEST_ANSWER: usize = 16 * 1024 * 1024;
const LONGEST_DIFF: usize = 1024 * 1024;

/// Arguments that make the output of `git diff` independent of the settings and of other programs.
pub const PLAIN_DIFF: [&str; 20] = [
    "-c",
    "core.quotePath=false",
    "-c",
    "diff.suppressBlankEmpty=false",
    "--no-optional-locks",
    "--literal-pathspecs",
    "diff",
    "--patch",
    "--no-color",
    "--no-ext-diff",
    "--no-textconv",
    "--full-index",
    "--unified=3",
    "--inter-hunk-context=0",
    "--src-prefix=a/",
    "--dst-prefix=b/",
    "--submodule=short",
    "--ignore-submodules=dirty",
    "--find-renames",
    "--indent-heuristic",
];

/// A repository, and what its look needs.
#[derive(Debug)]
pub struct Look {
    /// The top folder of the repository.
    pub top: PathBuf,
    pub project: Project,
    /// The environment variables that replace the filters of the repository.
    filters: Vec<(String, String)>,
}

/// A changed file in one area, from `git status`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub area: Area,
    pub path: String,
    pub state: ChangeState,
    /// Whether the path is without a replacement character for a byte that is not UTF-8.
    pub has_exact_path: bool,
    /// A number for the fields of the entry.
    pub id: u64,
}

impl Entry {
    /// Returns the paths that belong to the change, which are two for a renamed file.
    pub fn paths(&self) -> impl Iterator<Item = &str> {
        let from = match &self.state {
            ChangeState::Renamed { from } => Some(from.as_str()),
            _ => None,
        };
        from.into_iter().chain([self.path.as_str()])
    }
}

/// The diff of a file, before it becomes the lines for the window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Found {
    Patch(FilePatch),
    TooLarge,
    /// Git shows no diff, for example if only the line ends on the disk differ.
    Nothing,
}

/// The diff of a changed file, with a number for all that the window shows of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Compared {
    pub found: Found,
    pub id: u64,
    /// Whether a filter of the repository changes the file. Its diff has the text without the
    /// filter, so no part of it can be staged.
    is_filtered: bool,
}

impl Compared {
    fn new(entry: u64, found: Found, bytes: &[u8]) -> Self {
        let id = match found {
            // The window does not show the diff, so only the state counts.
            Found::TooLarge => entry,
            _ => number(&(entry, bytes)),
        };
        Self { found, id, is_filtered: false }
    }

    /// Returns the patch if a part of its lines can be staged.
    pub fn divisible(&self) -> Option<&FilePatch> {
        match &self.found {
            Found::Patch(patch) if patch.is_divisible() && !self.is_filtered => Some(patch),
            _ => None,
        }
    }

    fn diff(&self) -> Diff {
        let note = |text: &str| Diff { notes: vec![text.into()], ..Diff::default() };
        let mut diff = match &self.found {
            Found::Patch(patch) => patch.diff(),
            Found::TooLarge => note("The diff is too large for this view"),
            Found::Nothing => note("Git shows no difference in the text"),
        };
        diff.is_divisible = self.divisible().is_some();
        if self.is_filtered {
            diff.notes.push("The filter of the repository did not run for this diff".into());
        }
        diff
    }
}

/// The branch lines of `git status`.
#[derive(Debug, Default)]
struct Head {
    branch: Option<String>,
    has_commit: bool,
    upstream: Option<Upstream>,
}

impl Look {
    /// Prepares a look at the repository around a folder.
    pub fn new(folder: &Path) -> Result<Self, Problem> {
        let top = super::git(folder, |git| git.args(["rev-parse", "--show-toplevel"]));
        let top = top.map_err(Problem::System)?;
        // The name of a folder can also end in a line break.
        let project = repository(Path::new(top.strip_suffix('\n').unwrap_or(&top)));
        let project = project.map_err(system)?;
        let top = PathBuf::from(&project.folder);
        let filters = own_filters(&top).map_err(Problem::System)?;
        Ok(Self { top, project, filters })
    }

    /// Creates a command that only looks.
    pub fn command(&self) -> Command {
        let mut command = command(&self.top);
        only_look(&mut command).envs(self.filters.iter().map(|(name, value)| (name, value)));
        command
    }

    /// Runs a command that only looks, and returns its output.
    pub fn git(&self, arguments: &[&str]) -> Result<String, String> {
        let output = self.command().args(arguments).output();
        let output = output.map_err(|error| format!("Could not start Git: {error}"))?;
        if !output.status.success() {
            return Err(first_line(&output));
        }
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }

    /// Returns the state of the repository, with the diffs of the files in `open`.
    pub fn repository(&self, open: &[(Area, String)]) -> Result<Repository, String> {
        let (head, entries) = self.status()?;
        let is_open = |entry: &&Entry| {
            open.iter().any(|(area, path)| (*area, path) == (entry.area, &entry.path))
        };
        let wanted: Vec<_> = entries.iter().filter(is_open).collect();
        let mut compared = Vec::new();
        for area in [Area::Untracked, Area::Unstaged, Area::Staged] {
            let wanted: Vec<_> =
                wanted.iter().copied().filter(|entry| entry.area == area).collect();
            compared.extend(wanted.iter().copied().zip(self.compare(area, &wanted)?));
        }
        let file = |entry: &Entry| {
            let own = compared.iter().find(|(other, _)| *other == entry).map(|(_, own)| own);
            ChangedFile {
                area: entry.area,
                path: entry.path.clone(),
                state: entry.state.clone(),
                id: own.map_or(entry.id, |own| own.id),
                diff: own.map(Compared::diff),
            }
        };
        let last = head.has_commit.then(|| self.last_commit()).flatten();
        let distance = head.upstream.as_ref().and_then(|upstream| upstream.distance);
        let [unpushed, unpulled] = log::sides(self, distance.unwrap_or_default())?;
        Ok(Repository {
            folder: self.project.folder.clone(),
            branch: head.branch,
            last,
            upstream: head.upstream,
            merges: self.merged(),
            stashes: stash::list(self)?,
            unpushed,
            unpulled,
            files: entries.iter().map(file).collect(),
        })
    }

    /// Returns the changed files.
    pub fn entries(&self) -> Result<Vec<Entry>, String> {
        self.status().map(|(_, entries)| entries)
    }

    fn status(&self) -> Result<(Head, Vec<Entry>), String> {
        let mut git = self.command();
        git.args(["--no-optional-locks", "status", "--porcelain=v2", "-z", "--branch"]);
        git.args(["--untracked-files=normal", "--find-renames", "--ignore-submodules=dirty"]);
        let output = git.output().map_err(|error| format!("Could not start Git: {error}"))?;
        if !output.status.success() {
            return Err(first_line(&output));
        }
        let mut head = Head::default();
        let mut entries = Vec::new();
        let mut records = output.stdout.split(|byte| *byte == 0);
        while let Some(record) = records.next() {
            let from = record.starts_with(b"2 ").then(|| records.next()).flatten();
            if let Some(line) = record.strip_prefix(b"# branch.") {
                head.read(&String::from_utf8_lossy(line));
            } else {
                entries.extend(read_record(record, from));
            }
        }
        for entry in &mut entries {
            if let ChangeState::Conflict { has_marks } = &mut entry.state {
                *has_marks = self::has_marks(&self.top.join(&entry.path));
                entry.id = number(&(entry.id, *has_marks));
            }
        }
        entries.sort_by_key(|entry| entry.area);
        Ok((head, entries))
    }

    /// Returns the last commit, without a check of its signature by another program.
    fn last_commit(&self) -> Option<LastCommit> {
        let line = self.git(&["log", "-1", "--no-show-signature", "--no-color", "--format=%h %s"]);
        let line = line.ok()?;
        let (id, title) = line.trim_end().split_once(' ').unwrap_or((line.trim_end(), ""));
        Some(LastCommit { id: id.into(), title: title.into() })
    }

    /// Returns the path of a file that Git keeps for this working tree.
    pub fn own_file(&self, name: &str) -> Option<PathBuf> {
        let path = self.git(&["rev-parse", "--git-path", name]).ok()?;
        Some(self.top.join(path.strip_suffix('\n').unwrap_or(&path)))
    }

    /// Returns the branch or the commit that a merge in progress brings in.
    fn merged(&self) -> Option<String> {
        self.own_file("MERGE_HEAD").filter(|file| file.exists())?;
        let format = "--format=%(refname:short)";
        let names = ["refs/heads", "refs/remotes"];
        let name =
            self.git(&["for-each-ref", "--points-at=MERGE_HEAD", format, names[0], names[1]]);
        let name = name.ok().and_then(|names| names.lines().next().map(str::to_owned));
        name.or_else(|| Some(self.git(&["rev-parse", "--short", "MERGE_HEAD"]).ok()?.trim().into()))
    }

    /// Returns the diff of each entry. All of them are in the same area.
    pub fn compare(&self, area: Area, entries: &[&Entry]) -> Result<Vec<Compared>, String> {
        let is_conflict = |entry: &Entry| matches!(entry.state, ChangeState::Conflict { .. });
        let paths =
            entries.iter().filter(|entry| !is_conflict(entry)).flat_map(|entry| entry.paths());
        let paths: Vec<_> = paths.collect();
        let diffs = match area {
            _ if area == Area::Untracked || paths.is_empty() => Diffs::default(),
            Area::Staged => self.diffs(&["--cached"], &paths)?,
            _ => self.diffs(&[], &paths)?,
        };
        let filtered = self.filtered(&paths);
        let compare = |entry: &&Entry| {
            let mut compared = match (&entry.state, area) {
                (ChangeState::NewFolder, _) => Compared::new(entry.id, Found::Nothing, &[]),
                (ChangeState::Conflict { .. }, _) => {
                    self.compare_alone(entry, &["--", &entry.path])?
                }
                (_, Area::Untracked) => {
                    self.compare_alone(entry, &["--no-index", "--", "/dev/null", &entry.path])?
                }
                _ => diffs.compared(entry.id, &entry.path),
            };
            compared.is_filtered = filtered.contains(&entry.path);
            Ok(compared)
        };
        entries.iter().map(compare).collect()
    }

    /// Returns the diff of one file from its own process.
    fn compare_alone(&self, entry: &Entry, arguments: &[&str]) -> Result<Compared, String> {
        let mut git = self.command();
        git.args(PLAIN_DIFF).args(arguments);
        let (bytes, is_cut) = read_up_to(&mut git, LONGEST_DIFF)?;
        Ok(match bytes {
            _ if is_cut => Compared::new(entry.id, Found::TooLarge, &[]),
            bytes if bytes.starts_with(b"diff ") => {
                Compared::new(entry.id, Found::Patch(FilePatch::read(&bytes).0), &bytes)
            }
            bytes => Compared::new(entry.id, Found::Nothing, &bytes),
        })
    }

    /// Runs `git diff` for some paths, or for all without one.
    pub fn diffs(&self, arguments: &[&str], paths: &[&str]) -> Result<Diffs, String> {
        let mut git = self.command();
        git.args(PLAIN_DIFF).args(["--raw", "-z"]).args(arguments).arg("--").args(paths);
        let (bytes, is_cut) = read_up_to(&mut git, LONGEST_ANSWER)?;
        Ok(Diffs::read(&bytes, is_cut, false))
    }

    /// Returns the changes of a merge that none of its parents has.
    pub fn merge_diffs(&self, commit: &str, parents: &[&str]) -> Result<Diffs, String> {
        let mut git = self.command();
        git.args(PLAIN_DIFF).args(["--raw", "-z", "--cc", commit]).args(parents).arg("--");
        let (bytes, is_cut) = read_up_to(&mut git, LONGEST_ANSWER)?;
        Ok(Diffs::read(&bytes, is_cut, true))
    }

    /// Returns the paths that a filter of the repository changes.
    fn filtered(&self, paths: &[&str]) -> BTreeSet<String> {
        let name = |(_, value): &(String, String)| {
            let (name, _) = value.strip_prefix("filter.")?.rsplit_once('.')?;
            Some(name.to_owned())
        };
        let keys = self.filters.iter().filter(|(name, _)| name.starts_with("GIT_CONFIG_KEY_"));
        let own: BTreeSet<_> = keys.filter_map(name).collect();
        if own.is_empty() || paths.is_empty() {
            return BTreeSet::new();
        }
        let arguments = ["check-attr", "-z", "filter", "--"];
        let list = self.git(&[&arguments[..], paths].concat()).unwrap_or_default();
        let parts: Vec<_> = list.split('\0').collect();
        let filtered = parts.as_chunks().0.iter().filter(|[_, _, name]| own.contains(*name));
        filtered.map(|[path, ..]| (*path).to_owned()).collect()
    }
}

impl Head {
    /// Reads a line of `git status --branch` after its prefix.
    fn read(&mut self, line: &str) {
        let Some((name, value)) = line.split_once(' ') else { return };
        match name {
            "oid" => self.has_commit = value != "(initial)",
            "head" => self.branch = (value != "(detached)").then(|| value.to_owned()),
            "upstream" => {
                self.upstream = Some(Upstream { name: value.to_owned(), distance: None });
            }
            "ab" => {
                let count = |text: &str| text.get(1..)?.parse().ok();
                let counts = value.split_once(' ');
                let distance = counts.and_then(|(ahead, behind)| count(ahead).zip(count(behind)));
                if let Some(upstream) = &mut self.upstream {
                    upstream.distance = distance;
                }
            }
            _ => {}
        }
    }
}

/// The records of `git diff --raw`, each with the diff of its file.
#[derive(Debug, Default)]
pub struct Diffs {
    pub files: Vec<DiffOfFile>,
    /// A number for the whole output.
    pub id: u64,
}

#[derive(Debug)]
pub struct DiffOfFile {
    pub path: String,
    pub state: ChangeState,
    /// The bytes of the diff, or `None` if they are too long.
    bytes: Option<Vec<u8>>,
}

impl Diffs {
    /// Reads the output of Git. In the diffs of a merge, each record is for all parents. Without a merge,
    /// such a record stands for a file with a conflict, and Git writes no diff for it.
    fn read(bytes: &[u8], is_cut: bool, is_merge: bool) -> Self {
        let id = number(&bytes);
        let mut files = Vec::new();
        let mut rest = bytes;
        while rest.first() == Some(&b':') {
            let mut parts = rest.splitn(4, |byte| *byte == 0);
            let (Some(fields), Some(first), Some(second)) =
                (parts.next(), parts.next(), parts.next())
            else {
                break;
            };
            let fields = String::from_utf8_lossy(fields);
            let sign = fields.rsplit(' ').next().and_then(|sign| sign.chars().next());
            let has_two = !is_merge && matches!(sign, Some('R' | 'C'));
            let path = if has_two { second } else { first };
            let from = has_two.then(|| String::from_utf8_lossy(first).into_owned());
            let length =
                fields.len() + first.len() + 2 + if has_two { second.len() + 1 } else { 0 };
            rest = rest.get(length..).unwrap_or_default();
            if !is_merge && fields.starts_with("::") || sign == Some('U') {
                continue;
            }
            let is_submodule = fields.contains("160000");
            let state = state_of(sign.unwrap_or('M'), is_submodule, from);
            let path = String::from_utf8_lossy(path).into_owned();
            files.push(DiffOfFile { path, state, bytes: None });
        }
        // An empty record divides the two parts.
        rest = rest.strip_prefix(b"\0").unwrap_or(rest);
        for file in &mut files {
            let from = match &file.state {
                ChangeState::Renamed { from } => from,
                _ => &file.path,
            };
            let start = if is_merge {
                format!("diff --cc {}\n", quoted("", &file.path))
            } else {
                format!("diff --git {} {}\n", quoted("a/", from), quoted("b/", &file.path))
            };
            if !rest.starts_with(start.as_bytes()) {
                // Git shows no diff for the file, or the output has ended too early.
                let is_missing = is_cut && start.as_bytes().starts_with(rest);
                file.bytes = (!is_missing).then(Vec::new);
                continue;
            }
            let (_, after) = FilePatch::read(rest);
            let own = &rest[..rest.len() - after.len()];
            let is_whole = !is_cut || !after.is_empty();
            file.bytes = (is_whole && own.len() <= LONGEST_DIFF).then(|| own.to_vec());
            rest = after;
        }
        if is_merge {
            // Git has combined the other files without a change of the user.
            files.retain(|file| file.bytes.as_ref().is_none_or(|bytes| !bytes.is_empty()));
        }
        Self { files, id }
    }

    /// Returns the diff of a path. `entry` is the number of its state.
    fn compared(&self, entry: u64, path: &str) -> Compared {
        self.files
            .iter()
            .find(|file| file.path == path)
            .map_or_else(|| Compared::new(entry, Found::Nothing, &[]), |file| file.compared(entry))
    }
}

impl DiffOfFile {
    pub fn diff(&self) -> Diff {
        self.compared(0).diff()
    }

    fn compared(&self, entry: u64) -> Compared {
        match self.bytes.as_deref() {
            None => Compared::new(entry, Found::TooLarge, &[]),
            Some([]) => Compared::new(entry, Found::Nothing, &[]),
            Some(bytes) => Compared::new(entry, Found::Patch(FilePatch::read(bytes).0), bytes),
        }
    }
}

/// Reads one record of `git status --porcelain=v2`. A file can have a staged and an unstaged change.
/// `from` is the old path of a renamed file.
fn read_record(record: &[u8], from: Option<&[u8]>) -> Vec<Entry> {
    let count = match record.first() {
        Some(b'1') => 9,
        Some(b'2') => 10,
        Some(b'u') => 11,
        Some(b'?') => 2,
        _ => return Vec::new(),
    };
    let fields: Vec<_> = record.splitn(count, |byte| *byte == b' ').collect();
    let &[first, .., path] = fields.as_slice() else { return Vec::new() };
    if fields.len() < count {
        return Vec::new();
    }
    let from = from.map(|from| String::from_utf8_lossy(from).into_owned());
    let text = String::from_utf8_lossy(path);
    let entry = |area, state, known: &[&[u8]]| Entry {
        area,
        path: text.trim_end_matches('/').to_owned(),
        id: number(&(area, &state, path, known)),
        state,
        has_exact_path: str::from_utf8(path).is_ok(),
    };
    if first == b"?" {
        let is_folder = path.ends_with(b"/");
        let state = if is_folder { ChangeState::NewFolder } else { ChangeState::New };
        return vec![entry(Area::Untracked, state, &[])];
    }
    if first == b"u" {
        let state = ChangeState::Conflict { has_marks: false };
        return vec![entry(Area::Unstaged, state, &fields[1..])];
    }
    let is_submodule = fields[2].first() == Some(&b'S');
    let state = |sign: u8| {
        let from = from.clone().filter(|_| matches!(sign, b'R' | b'C'));
        state_of(char::from(sign), is_submodule, from)
    };
    let mut entries = Vec::new();
    // The fields are the signs, the submodule, the modes in the last commit, in the index and on the
    // disk, and the hashes in the last commit and in the index.
    let &[staged, unstaged] = fields[1] else { return Vec::new() };
    if unstaged != b'.' {
        let known = [fields[2], fields[4], fields[5], fields[7]];
        entries.push(entry(Area::Unstaged, state(unstaged), &known));
    }
    if staged != b'.' {
        let known = [fields[3], fields[4], fields[6], fields[7]];
        entries.push(entry(Area::Staged, state(staged), &known));
    }
    entries
}

fn state_of(sign: char, is_submodule: bool, from: Option<String>) -> ChangeState {
    match (sign, from) {
        ('R', Some(from)) => ChangeState::Renamed { from },
        ('A' | 'C', _) => ChangeState::New,
        ('D', _) => ChangeState::Deleted,
        _ if is_submodule => ChangeState::Submodule,
        ('T', _) => ChangeState::Retyped,
        _ => ChangeState::Modified,
    }
}

/// Whether a file has a mark that Git writes around the two versions of a conflict.
fn has_marks(path: &Path) -> bool {
    if !fs::metadata(path).is_ok_and(|data| data.is_file()) {
        return false;
    }
    let Ok(file) = File::open(path) else { return false };
    let mut reader = BufReader::new(file.take(LONGEST_ANSWER as u64));
    let mut line = Vec::new();
    while reader.read_until(b'\n', &mut line).is_ok_and(|count| count > 0) {
        if line.starts_with(b"<<<<<<< ") || line.starts_with(b">>>>>>> ") {
            return true;
        }
        line.clear();
    }
    false
}

/// Returns a number for a value, which is the same only for the same value.
pub fn number(value: &impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

/// Runs a diff and returns its output up to a length, and whether it is longer. Git ends with the
/// code 1 if two files without a repository differ.
fn read_up_to(git: &mut Command, longest: usize) -> Result<(Vec<u8>, bool), String> {
    let git = git.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut git = git.spawn().map_err(|error| format!("Could not start Git: {error}"))?;
    let (output, errors) = (git.stdout.take(), git.stderr.take());
    // Git waits as soon as one of the two is full, so both have to be read at the same time.
    let errors = thread::spawn(move || {
        let mut text = Vec::new();
        let _ = errors.map(|mut errors| errors.read_to_end(&mut text));
        text
    });
    let mut bytes = Vec::new();
    let read = output.map(|output| output.take(longest as u64 + 1).read_to_end(&mut bytes));
    let is_cut = bytes.len() > longest;
    if is_cut {
        bytes.truncate(longest);
        let _ = git.kill();
    }
    let status = git.wait().map_err(|error| error.to_string())?;
    let stderr = errors.join().unwrap_or_default();
    if let Some(Err(error)) = read {
        return Err(error.to_string());
    }
    if is_cut || status.success() || status.code() == Some(1) {
        return Ok((bytes, is_cut));
    }
    Err(first_line(&Output { status, stdout: Vec::new(), stderr }))
}
