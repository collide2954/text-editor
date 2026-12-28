//! The files of a project, without those that Git ignores.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use ignore::{DirEntry, WalkBuilder, WalkParallel, WalkState};
use text_editor_protocol::Answer;

use crate::trusted::{has_any, has_home};

/// The number of files in a list. A larger one would make each key in the prompt slow.
const MOST: usize = 200_000;

/// Returns the folder of the project that a folder is in. This is the nearest folder with a `.git`, or
/// else the nearest one with a build file in `names`. Without both, it is the folder itself.
///
/// The home folder is no project, because the list would then contain every file of the user.
pub fn root(folder: &Path, names: &[String]) -> io::Result<PathBuf> {
    let folder = dunce::canonicalize(folder)?;
    let nearest = |names: &[String]| {
        let mut parents = folder.ancestors().take_while(|folder| !has_home(folder));
        parents.find(|folder| has_any(folder, names)).map(Path::to_owned)
    };
    let found = nearest(&[".git".to_owned()]).or_else(|| nearest(names));
    match found {
        Some(root) => Ok(root),
        None if has_home(&folder) => {
            let text = format!("{} is not in a project", folder.display());
            Err(io::Error::other(text))
        }
        None => Ok(folder),
    }
}

/// Returns a walk through the files of a project. With `all`, it includes the ignored ones.
fn walk(root: &Path, all: bool) -> WalkParallel {
    let mut walk = WalkBuilder::new(root);
    walk.hidden(false)
        .ignore(false)
        // The files of a project without a repository can have a `.gitignore` too. One above the project
        // does not belong to it.
        .parents(false)
        .require_git(false)
        .git_ignore(!all)
        .git_global(!all)
        .git_exclude(!all)
        .filter_entry(|entry| entry.file_name() != ".git");
    walk.build_parallel()
}

/// Whether this is a file, or a link to one.
fn is_file(entry: &DirEntry) -> bool {
    entry
        .file_type()
        .is_some_and(|kind| kind.is_file() || kind.is_symlink() && entry.path().is_file())
}

/// Returns the path of a file relative to a folder, with `/` as the separator. A path that is not
/// UTF-8 or contains a line break does not fit in a list.
pub fn inside(root: &Path, path: &Path) -> Option<String> {
    let path = path.strip_prefix(root).ok()?.to_str()?;
    if path.contains(char::is_control) {
        return None;
    }
    Some(if cfg!(windows) { path.replace('\\', "/") } else { path.to_owned() })
}

/// Returns the files of a project in the order of their names. A folder that cannot be read is left out.
pub fn files(root: &Path, all: bool) -> Answer {
    let count = AtomicUsize::new(0);
    let has_room = || count.fetch_add(1, Ordering::Relaxed) < MOST;
    let mut paths = paths(root, all, is_file, has_room);
    paths.sort_unstable();
    let is_cut = count.into_inner() > MOST;
    Answer::ProjectFiles { root: root.to_string_lossy().into_owned(), paths, is_cut }
}

/// Returns the files of a project in any order. A link to a file is left out, because its file can be in
/// the project too. The walk ends early if `is_over` returns `true`.
pub fn own_files(root: &Path, all: bool, is_over: impl Fn() -> bool + Sync) -> Vec<String> {
    let is_own = |entry: &DirEntry| entry.file_type().is_some_and(|kind| kind.is_file());
    paths(root, all, is_own, || !is_over())
}

/// Returns the paths that `wants` accepts, until `continues` returns `false` for one of them.
fn paths(
    root: &Path,
    all: bool,
    wants: impl Fn(&DirEntry) -> bool + Sync,
    continues: impl Fn() -> bool + Sync,
) -> Vec<String> {
    let found = Mutex::new(Vec::new());
    walk(root, all).run(|| {
        let mut own = Own { paths: Vec::new(), all: &found };
        let (wants, continues) = (&wants, &continues);
        Box::new(move |entry| {
            let Some(entry) = entry.ok().filter(wants) else { return WalkState::Continue };
            let Some(path) = inside(root, entry.path()) else { return WalkState::Continue };
            if !continues() {
                return WalkState::Quit;
            }
            own.paths.push(path);
            WalkState::Continue
        })
    });
    found.into_inner().unwrap_or_default()
}

/// The paths that one thread of a walk has found. They go to the others at its end.
struct Own<'a> {
    paths: Vec<String>,
    all: &'a Mutex<Vec<String>>,
}

impl Drop for Own<'_> {
    fn drop(&mut self) {
        if let Ok(mut all) = self.all.lock() {
            all.append(&mut self.paths);
        }
    }
}
