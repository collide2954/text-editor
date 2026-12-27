//! Exact copies of the files that a discard changes.
//!
//! A filter of the repository or a setting for line ends can change a file on its way into Git and back.
//! The patch of a discard then lacks a part of the old file. The copies are beside the patches, for the
//! same 30 days.

use std::fs::{self, File};
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tempfile::NamedTempFile;

use super::look::Look;
use super::patch::quoted;
use super::{command, run_with_input};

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
}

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
        Ok(Some(Self { path: path.to_owned(), from, held, left: None, is_plain: false }))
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
fn converted<'a>(look: &Look, paths: &[&'a str]) -> Vec<&'a str> {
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

/// Writes a copy to a path, with its permissions. A crash leaves the old or the new file.
fn write(held: &Path, path: &Path) -> io::Result<()> {
    make_folder(path)?;
    let folder = path.parent().ok_or(ErrorKind::InvalidInput)?;
    let mut new = NamedTempFile::with_prefix_in(".text-editor-", folder)?;
    let mut old = File::open(held)?;
    io::copy(&mut old, &mut new)?;
    new.as_file().set_permissions(old.metadata()?.permissions())?;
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
