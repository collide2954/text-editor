//! Exact copies of the files that a discard, an abort or a skip changes.
//!
//! A filter of the repository or a setting for line ends can change a file on its way into Git and back.
//! The patch of a discard then lacks a part of the old file. The copies are beside the patches, for the
//! same 30 days.
//!
//! An abort or a skip also changes the commit below a file, so the exact file can be wrong afterwards. The
//! copy then has the version of the old commit too, and the undo merges the changes between these two
//! into the file on the disk.

use std::collections::HashSet;
use std::ffi::OsString;
use std::fs::{self, File, Permissions};
use std::io::{self, ErrorKind, Read};
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::{Deserialize, Serialize};
use tempfile::NamedTempFile;
use text_editor_protocol::Problem;

use super::look::Look;
use super::patch::quoted;
use super::{command, run_with_input, run_with_output};

/// The state of a path on the disk.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum State {
    Missing,
    /// A file whose exact content has this hash.
    File(String),
    /// A symbolic link or a folder.
    Other,
}

/// A file as it was before a discard.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Original {
    /// The path in the repository.
    pub path: String,
    /// The old name of a renamed file, which exists again after the discard.
    pub from: Option<String>,
    /// The copy, or `None` if the file was missing.
    pub held: Option<PathBuf>,
    /// The states of `path` and `from` after the discard, or `None` if the discard did not end.
    pub left: Option<Vec<State>>,
    /// Whether Git stores the file exactly as it is, so that the patch alone brings it back.
    pub is_plain: bool,
    /// The version of the commit before an abort or a skip. A discard does not need it.
    #[serde(default)]
    pub before: Option<Before>,
}

/// The version of a file in a commit, as Git writes it to the disk.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Before {
    Missing,
    /// The path of a copy.
    File(PathBuf),
}

/// The old text does not fit to the file on the disk.
#[derive(Debug)]
pub struct NoFit;

impl Original {
    /// Copies a file into `held`. Returns `None` for a symbolic link or a folder, which only the patch
    /// brings back.
    pub fn keep(
        look: &Look,
        path: &str,
        from: Option<&str>,
        held: PathBuf,
    ) -> io::Result<Option<Self>> {
        let place = look.top.join(path);
        let held = match fs::symlink_metadata(&place) {
            Ok(data) if data.is_file() => {
                let mut copy = File::create_new(&held)?;
                io::copy(&mut File::open(&place)?, &mut copy)?;
                copy.set_permissions(data.permissions())?;
                // Windows refuses this for a file that is open only to read.
                copy.sync_all()?;
                Some(held)
            }
            Ok(_) => return Ok(None),
            Err(error) if is_missing(&error) => None,
            Err(error) => return Err(error),
        };
        let from = from.map(str::to_owned);
        let path = path.to_owned();
        Ok(Some(Self { path, from, held, left: None, is_plain: false, before: None }))
    }

    pub fn paths(&self) -> impl Iterator<Item = &str> {
        [self.path.as_str()].into_iter().chain(self.from.as_deref())
    }

    /// Whether the files are still as the discard has left them.
    pub fn is_unchanged(&self, look: &Look) -> bool {
        let paths: Vec<_> = self.paths().collect();
        let left = self.left.as_ref().filter(|left| !left.contains(&State::Other));
        self.held.as_ref().is_none_or(|held| held.is_file())
            && left.is_some_and(|left| states(look, &paths).as_ref() == Some(left))
    }

    /// Brings the exact file back. The caller has checked that nothing has changed since the discard.
    pub fn bring_back(&self, look: &Look) -> io::Result<()> {
        let path = look.top.join(&self.path);
        match &self.held {
            Some(held) => write(held, &path)?,
            None => remove(&path)?,
        }
        self.from.as_ref().map_or(Ok(()), |from| remove(&look.top.join(from)))
    }

    /// Whether the file was still as in the last commit.
    pub fn is_unused(&self) -> bool {
        match (&self.held, &self.before) {
            (None, Some(Before::Missing)) => true,
            (Some(held), Some(Before::File(before))) => {
                fs::read(held).is_ok_and(|held| fs::read(before).is_ok_and(|own| own == held))
            }
            _ => false,
        }
    }

    /// Whether the file on the disk is the old one.
    pub fn is_back(&self, look: &Look) -> bool {
        let held = self.held.as_ref().map(fs::read).transpose();
        held.is_ok_and(|held| content(&look.top.join(&self.path)).is_ok_and(|now| now == held))
    }

    /// Returns the text that the file must have after its patch, or `None` if the patch is enough.
    /// `is_plain` is whether Git stores the file on the disk exactly as it is.
    pub fn after_patch(&self, look: &Look, is_plain: bool) -> Result<Option<Vec<u8>>, NoFit> {
        let path = look.top.join(&self.path);
        let (now, before) = match &self.before {
            None if self.is_plain && is_plain => return Ok(None),
            None => return Err(NoFit),
            Some(Before::Missing) => (content(&path), None),
            Some(Before::File(copy)) => (content(&path), Some(copy)),
        };
        let now = now.map_err(|_| NoFit)?;
        let old = before.map(fs::read).transpose().map_err(|_| NoFit)?;
        match (&self.held, before) {
            (held, _) if now == old => held.as_ref().map(fs::read).transpose().map_err(|_| NoFit),
            // The check of the patch finds the new file in its place.
            (Some(_), None) => Ok(None),
            (Some(held), Some(before)) if now.is_some() => {
                let mut git = look.command();
                git.args(["merge-file", "--stdout", "--quiet"]).args([held, before, &path]);
                let merged = git.output().ok().filter(|output| output.status.success());
                merged.map(|output| Some(output.stdout)).ok_or(NoFit)
            }
            _ => Err(NoFit),
        }
    }

    /// Returns the file to its place after a failed discard. Git deletes a file before it writes the new
    /// one, so the place can be empty.
    pub fn put_back(&self, look: &Look) -> Result<(), String> {
        let Some(held) = &self.held else { return Ok(()) };
        let path = look.top.join(&self.path);
        let is_same = || Some(fs::read(&path).ok()? == fs::read(held).ok()?);
        if is_same() == Some(true) {
            return Ok(());
        }
        // A move also works on a full disk. Without one, the new content must first make place.
        let moved = make_folder(&path).and_then(|()| fs::rename(held, &path));
        moved.or_else(|_| remove(&path).and_then(|()| write(held, &path))).map_err(|error| {
            let (name, held) = (&self.path, held.display());
            format!("{name} could not come back ({error}). Its text is in {held}")
        })
    }
}

/// Adds the version of the last commit to each file, and leaves out the files without an exact copy and
/// without this version. `folder` is an empty one for the copies.
pub fn add_before(
    look: &Look,
    originals: &mut Vec<Original>,
    folder: &Path,
) -> Result<(), Problem> {
    let index = folder.with_extension("index");
    let git = |arguments: &[&str]| {
        let mut git = command(&look.top);
        git.args(arguments).env("GIT_INDEX_FILE", &index);
        git
    };
    let read = |mut git: Command| run_with_input(&mut git, Vec::new()).map_err(Problem::System);
    read(git(&["read-tree", "HEAD"]))?;
    let names = read(git(&["ls-files", "-z"]))?;
    let names = String::from_utf8_lossy(&names);
    let names: HashSet<_> = names.split('\0').collect();
    let known = originals.iter().map(|own| own.path.as_str()).filter(|path| names.contains(path));
    let list: String = known.flat_map(|path| [path, "\0"]).collect();
    let mut start = folder.as_os_str().to_owned();
    start.push("/");
    let mut option = OsString::from("--prefix=");
    option.push(start);
    // A filter that fails leaves its file out.
    let mut checkout = git(&["checkout-index", "--quiet", "-z", "--stdin"]);
    run_with_output(checkout.arg(option), list.into_bytes()).map_err(Problem::System)?;
    let _ = fs::remove_file(&index);
    originals.retain_mut(|own| {
        let copy = folder.join(&own.path);
        own.before = if !names.contains(own.path.as_str()) {
            Some(Before::Missing)
        } else if fs::symlink_metadata(&copy).is_ok_and(|data| data.is_file()) {
            Some(Before::File(copy))
        } else {
            None
        };
        own.held.is_some() || own.before.is_some()
    });
    Ok(())
}

/// Sets for each file whether Git stores it exactly as it is. This runs the filters of the repository, and
/// a filter that fails is not exact.
pub fn compare<'a>(look: &Look, originals: impl Iterator<Item = &'a mut Original>) {
    let originals: Vec<_> = originals.collect();
    let paths = originals.iter().filter(|own| own.held.is_some());
    let paths: Vec<_> = paths.map(|own| own.path.clone()).collect();
    let paths: Vec<_> = paths.iter().map(String::as_str).collect();
    let changed = converted(look, &paths);
    for own in originals {
        own.is_plain = !changed.contains(&own.path.as_str());
    }
}

/// Sets the states after the discard.
pub fn finish<'a>(look: &Look, originals: impl Iterator<Item = &'a mut Original>) {
    let originals: Vec<_> = originals.collect();
    let all: Vec<_> = originals.iter().flat_map(|own| own.paths()).map(str::to_owned).collect();
    let all: Vec<_> = all.iter().map(String::as_str).collect();
    let Some(found) = states(look, &all) else { return };
    let is_file = |(_, state): &(&&str, &State)| matches!(state, State::File(_));
    let files: Vec<_> = all.iter().zip(&found).filter(is_file).map(|(path, _)| *path).collect();
    let changed = converted(look, &files);
    let mut found = found.into_iter();
    for own in originals {
        let is_changed = own.paths().any(|path| changed.contains(&path));
        own.is_plain &= !is_changed;
        own.left = Some(found.by_ref().take(own.paths().count()).collect());
    }
}

/// Returns the files that Git stores with another content than the one on the disk.
pub fn converted<'a>(look: &Look, paths: &[&'a str]) -> Vec<&'a str> {
    let hashes = hashes(look, paths, &["--no-filters"]).zip(hashes(look, paths, &[]));
    let Some((exact, stored)) = hashes else { return paths.to_vec() };
    let pairs = paths.iter().zip(exact.iter().zip(&stored));
    pairs.filter(|(_, (exact, stored))| exact != stored).map(|(path, _)| *path).collect()
}

/// Returns the state of each path, or `None` if Git cannot read one of the files.
fn states(look: &Look, paths: &[&str]) -> Option<Vec<State>> {
    let state = |path: &&str| match fs::symlink_metadata(look.top.join(path)) {
        Ok(data) if data.is_file() => State::File(String::new()),
        Err(error) if is_missing(&error) => State::Missing,
        _ => State::Other,
    };
    let mut states: Vec<_> = paths.iter().map(state).collect();
    let is_file = |(_, state): &(&&str, &State)| matches!(state, State::File(_));
    let files: Vec<_> = paths.iter().zip(&states).filter(is_file).map(|(path, _)| *path).collect();
    let mut hashes = hashes(look, &files, &["--no-filters"])?.into_iter();
    for state in &mut states {
        if let State::File(hash) = state {
            *hash = hashes.next()?;
        }
    }
    Some(states)
}

/// Returns the hash that Git computes for each file. This writes nothing.
fn hashes(look: &Look, paths: &[&str], options: &[&str]) -> Option<Vec<String>> {
    if paths.is_empty() {
        return Some(Vec::new());
    }
    let list: String = paths.iter().map(|path| quoted("", path) + "\n").collect();
    let mut git = command(&look.top);
    git.args(["hash-object", "--stdin-paths"]).args(options);
    let hashes = String::from_utf8(run_with_input(&mut git, list.into_bytes()).ok()?).ok()?;
    let hashes: Vec<_> = hashes.lines().map(str::to_owned).collect();
    (hashes.len() == paths.len()).then_some(hashes)
}

/// Writes a copy to a path, with its permissions.
fn write(held: &Path, path: &Path) -> io::Result<()> {
    let mut old = File::open(held)?;
    let permissions = old.metadata()?.permissions();
    write_from(&mut old, permissions, path)
}

/// Replaces the text of a file.
pub fn replace(path: &Path, text: &[u8]) -> io::Result<()> {
    write_from(&mut &*text, fs::metadata(path)?.permissions(), path)
}

/// Returns the text of a file, or `None` if it is missing. Anything else at the path is an error.
fn content(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match fs::symlink_metadata(path) {
        Ok(data) if data.is_file() => fs::read(path).map(Some),
        Ok(_) => Err(ErrorKind::InvalidInput.into()),
        Err(error) if is_missing(&error) => Ok(None),
        Err(error) => Err(error),
    }
}

/// Writes a file. A crash leaves the old or the new one.
fn write_from(text: &mut impl Read, permissions: Permissions, path: &Path) -> io::Result<()> {
    make_folder(path)?;
    let folder = path.parent().ok_or(ErrorKind::InvalidInput)?;
    let mut new = NamedTempFile::with_prefix_in(".text-editor-", folder)?;
    io::copy(text, &mut new)?;
    new.as_file().set_permissions(permissions)?;
    new.as_file().sync_all()?;
    new.persist(path).map(drop).map_err(|error| error.error)
}

fn make_folder(path: &Path) -> io::Result<()> {
    path.parent().map_or(Ok(()), fs::create_dir_all)
}

fn remove(path: &Path) -> io::Result<()> {
    fs::remove_file(path).or_else(|error| if is_missing(&error) { Ok(()) } else { Err(error) })
}

/// Whether an error says that nothing is at a path. A part of the path can also be a file.
fn is_missing(error: &io::Error) -> bool {
    matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory)
}
