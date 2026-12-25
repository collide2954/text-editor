//! Work on files and folders: copies, moves, deletes and new folders. Each work can be taken back.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, Metadata};
use std::io::{self, ErrorKind};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use text_editor_protocol::{Answer, Problem, Step, Work};

use crate::bin::{Bin, Kept};
use crate::files::from_home;

/// A value, or the reason for people why there is none.
pub type Outcome<T> = Result<T, String>;

/// What a step did.
#[derive(Debug)]
enum Done {
    Copied(PathBuf),
    Moved { from: PathBuf, to: PathBuf },
    Deleted(Kept),
    Made(PathBuf),
}

/// All work of one window, by its number and with the newest step at the end.
#[derive(Clone, Debug)]
pub struct Works {
    bin: Arc<Bin>,
    done: Arc<Mutex<BTreeMap<u64, Vec<Done>>>>,
}

impl Works {
    pub fn new(bin: Bin) -> Self {
        Self { bin: Arc::new(bin), done: Arc::default() }
    }

    /// The steps of a work, unless something is in the way. It changes nothing.
    pub fn plan(&self, work: &Work) -> Result<Answer, Problem> {
        let steps = steps(work).and_then(|steps| self.check(&steps).map(|()| steps));
        steps.map(Answer::Plan).map_err(Problem::System)
    }

    /// Does the steps of a plan. When one fails, copies keep what is done, and all other work goes
    /// back to the start.
    pub fn run(&self, steps: &[Step]) -> Result<Answer, Problem> {
        let mut done = Vec::new();
        let result = self
            .check(steps)
            .and_then(|()| in_order(steps).iter().try_for_each(|step| self.step(step, &mut done)));
        let is_copy = steps.iter().any(|step| matches!(step, Step::Copy { .. }));
        let mut problem = result.err();
        if let Some(problem) = problem.as_mut().filter(|_| !is_copy)
            && let Err(other) = self.reverse(&mut done)
        {
            problem.push_str(". ");
            problem.push_str(&other);
        }
        if done.is_empty() {
            return Err(Problem::System(
                problem.unwrap_or_else(|| "There is nothing to do".into()),
            ));
        }
        let mut all = self.done();
        let work = all.last_key_value().map_or(0, |(last, _)| last + 1);
        all.insert(work, done);
        Ok(Answer::Worked { work, problem })
    }

    /// Takes a work back from its last step to its first. What fails stays for another try.
    pub fn take_back(&self, work: u64) -> Result<Answer, Problem> {
        let mut done = self.done().get_mut(&work).map_or_default(std::mem::take);
        if done.is_empty() {
            return Err(Problem::System("This work is not there any more".into()));
        }
        let result = self.reverse(&mut done);
        self.done().insert(work, done);
        result.map(|()| Answer::Done).map_err(Problem::System)
    }

    fn done(&self) -> MutexGuard<'_, BTreeMap<u64, Vec<Done>>> {
        self.done.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Finds what is in the way of some steps before the first of them.
    fn check(&self, steps: &[Step]) -> Outcome<()> {
        let leaving: BTreeSet<_> = steps
            .iter()
            .filter_map(|step| match step {
                Step::Move { from, .. } => Some(Path::new(from)),
                _ => None,
            })
            .collect();
        let mut names = BTreeSet::new();
        for step in steps {
            let (from, to) = match step {
                Step::Copy { from, to } | Step::Move { from, to } => (Some(from), Some(to)),
                Step::Delete { path } => (Some(path), None),
                Step::MakeFolder { path } => (None, Some(path)),
            };
            let data = from.map(|from| {
                fs::symlink_metadata(from).map_err(|error| said(Path::new(from), &error))
            });
            let data = data.transpose()?;
            let Some(to) = to else {
                from.map_or(Ok(()), |from| self.bin.check(Path::new(from)))?;
                continue;
            };
            if !names.insert(key(to)) {
                return Err(format!("Two of them would become {to}"));
            }
            let holder = holder(Path::new(to));
            if holder.is_some_and(|path| from == Some(to) || !leaving.contains(&*path)) {
                return Err(format!("{to} is there already"));
            }
            if let (Some(from), Some(data)) = (from, data) {
                let folder = Path::new(to).parent().unwrap_or(Path::new(""));
                if !folder.is_dir() {
                    return Err(format!("There is no folder {}", folder.display()));
                }
                // The path of the original can lead through a link.
                let from_real = dunce::canonicalize(from).unwrap_or_else(|_| from.into());
                if data.is_dir() && folder.starts_with(from_real) {
                    return Err(format!("{from} cannot go into itself"));
                }
            }
        }
        Ok(())
    }

    fn step(&self, step: &Step, done: &mut Vec<Done>) -> Outcome<()> {
        match step {
            Step::Copy { from, to } => {
                copy(Path::new(from), Path::new(to))?;
                done.push(Done::Copied(to.into()));
            }
            Step::Move { from, to } => match rename(Path::new(from), Path::new(to)) {
                Ok(()) => done.push(Done::Moved { from: from.into(), to: to.into() }),
                // To another disk, a move is a copy, and the original goes into the bin.
                Err(error) if error.kind() == ErrorKind::CrossesDevices => {
                    self.bin.check(Path::new(from))?;
                    copy(Path::new(from), Path::new(to))?;
                    done.push(Done::Copied(to.into()));
                    done.push(Done::Deleted(self.bin.put(Path::new(from))?));
                }
                Err(error) => return Err(said(Path::new(from), &error)),
            },
            Step::Delete { path } => done.push(Done::Deleted(self.bin.put(Path::new(path))?)),
            Step::MakeFolder { path } => {
                let missing = Path::new(path).ancestors().take_while(|path| !is_there(path));
                for folder in missing.collect::<Vec<_>>().into_iter().rev() {
                    fs::create_dir(folder).map_err(|error| said(folder, &error))?;
                    done.push(Done::Made(folder.into()));
                }
            }
        }
        Ok(())
    }

    /// Takes steps back from the last to the first, until none is left or one fails.
    fn reverse(&self, done: &mut Vec<Done>) -> Outcome<()> {
        while let Some(step) = done.last() {
            match step {
                Done::Copied(path) if !is_there(path) => {}
                Done::Copied(path) => self.bin.put(path).map(drop)?,
                Done::Moved { from, to } => match rename(to, from) {
                    Err(error) if error.kind() == ErrorKind::AlreadyExists => {
                        return Err(format!("{} is there already", from.display()));
                    }
                    result => result.map_err(|error| said(to, &error))?,
                },
                Done::Deleted(kept) => Bin::restore(kept)?,
                Done::Made(path) if !is_there(path) => {}
                // It fails when something is in the folder.
                Done::Made(path) => fs::remove_dir(path).map_err(|error| said(path, &error))?,
            }
            done.pop();
        }
        Ok(())
    }
}

/// The steps of a work with full paths.
fn steps(work: &Work) -> Outcome<Vec<Step>> {
    Ok(match work {
        Work::Copy { paths, to } => {
            let step = |(from, to)| Step::Copy { from, to };
            targets(paths.clone(), to)?.into_iter().map(step).collect()
        }
        Work::Move { paths, to } => {
            let step = |(from, to)| Step::Move { from, to };
            targets(outer(paths), to)?.into_iter().map(step).collect()
        }
        Work::Rename { names } => {
            names.iter().map(|(path, name)| new_name(path, name)).collect::<Outcome<_>>()?
        }
        Work::Delete { paths } => {
            outer(paths).into_iter().map(|path| Step::Delete { path }).collect()
        }
        Work::MakeFolder { path } => vec![Step::MakeFolder { path: text(&full(path)?) }],
    })
}

/// Where each path goes. A folder that is there takes them all, and one path can get a new name.
fn targets(paths: Vec<String>, to: &str) -> Outcome<Vec<(String, String)>> {
    let folder = full(to)?;
    if !folder.is_dir() {
        let ends_as_folder = to.ends_with(std::path::is_separator);
        return match <[String; 1]>::try_from(paths) {
            Ok([path]) if !ends_as_folder => Ok(vec![(path, text(&folder))]),
            _ => Err(format!("There is no folder {}", folder.display())),
        };
    }
    let target = |path: String| {
        let name = Path::new(&path).file_name().ok_or_else(|| format!("{path} has no name"))?;
        let to = text(&folder.join(name));
        Ok((path, to))
    };
    paths.into_iter().map(target).collect()
}

fn new_name(path: &str, name: &str) -> Outcome<Step> {
    let mut parts = Path::new(name).components();
    let is_one = matches!(parts.next(), Some(Component::Normal(part)) if part == name);
    // On Windows, a colon would write into a hidden part of a file.
    let is_one = is_one && parts.next().is_none() && !(cfg!(windows) && name.contains(':'));
    if !is_one {
        return Err(format!("\u{201c}{name}\u{201d} cannot be a name"));
    }
    Ok(Step::Move { from: path.into(), to: text(&Path::new(path).with_file_name(name)) })
}

/// The paths without those in a folder that is also there.
fn outer(paths: &[String]) -> Vec<String> {
    let is_in = |path: &str| {
        let mut above = Path::new(path).ancestors().skip(1);
        above.any(|above| paths.iter().any(|other| Path::new(other) == above))
    };
    paths.iter().filter(|path| !is_in(path)).cloned().collect()
}

/// The full path. It has no links, except that the last part can be one to a file.
fn full(path: &str) -> Outcome<PathBuf> {
    let path = std::path::absolute(from_home(path)).map_err(|error| said(path.as_ref(), &error))?;
    let real = |path: &Path| dunce::canonicalize(path).ok();
    let in_folder = || Some(real(path.parent()?)?.join(path.file_name()?));
    Ok(real(&path).filter(|path| path.is_dir()).or_else(in_folder).unwrap_or(path))
}

fn text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// What two names for the same file have in common. On Windows, large and small letters are the
/// same.
fn key(path: &str) -> String {
    if cfg!(windows) { path.to_lowercase() } else { path.to_owned() }
}

/// The steps in an order in which each new name is free. What is deeper comes first, because the
/// path of its folder can change after it. Names that go around in a circle need one in between.
fn in_order(steps: &[Step]) -> Vec<Step> {
    let mut folders = BTreeMap::<_, Vec<_>>::new();
    let mut order = Vec::new();
    for step in steps {
        if let Step::Move { from, to } = step {
            let folder = Path::new(from).parent();
            let depth = folder.map_or(0, |folder| folder.components().count());
            folders.entry((Reverse(depth), folder)).or_default().push((from, to));
        } else {
            order.push(step.clone());
        }
    }
    let mut number = 0;
    for moves in folders.values() {
        let leaving: BTreeSet<_> = moves.iter().map(|(from, _)| key(from)).collect();
        let (mut free, mut last) = (Vec::new(), Vec::new());
        for &(from, to) in moves {
            let step =
                |from: &String, to: &String| Step::Move { from: from.clone(), to: to.clone() };
            // Another case of the same name is free.
            if !leaving.contains(&key(to)) || key(from) == key(to) {
                free.push(step(from, to));
                continue;
            }
            let name = format!(".text-editor-{}-{number}", std::process::id());
            number += 1;
            let between = text(&Path::new(from).with_file_name(name));
            order.push(step(from, &between));
            last.push(step(&between, to));
        }
        order.append(&mut free);
        order.append(&mut last);
    }
    order
}

/// The path of what has a name now, as its folder writes it. Where large and small letters are the
/// same, that can be the name in another case.
fn holder(path: &Path) -> Option<PathBuf> {
    if !is_there(path) {
        return None;
    }
    let (Some(folder), Some(name)) = (path.parent(), path.file_name()) else {
        return Some(path.into());
    };
    let small = name.to_string_lossy().to_lowercase();
    let mut other = None;
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let found = entry.file_name();
        if found == name {
            return Some(path.into());
        }
        if found.to_string_lossy().to_lowercase() == small {
            other = Some(folder.join(found));
        }
    }
    Some(other.unwrap_or_else(|| path.into()))
}

/// Whether something has this name, which can be a link to nothing.
pub fn is_there(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

pub fn said(path: &Path, error: &io::Error) -> String {
    format!("{}: {error}", path.display())
}

/// Gives a file or a folder another place on the same disk. It never replaces what is there.
pub fn rename(from: &Path, to: &Path) -> io::Result<()> {
    // The name in another case, which no other file has.
    if from != to && holder(to).is_some_and(|path| path == from) {
        return fs::rename(from, to);
    }
    #[cfg(target_os = "linux")]
    {
        use rustix::fs::{CWD, RenameFlags, renameat_with};
        use rustix::io::Errno;

        match renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE) {
            // Some file systems do not know this call.
            Err(Errno::INVAL | Errno::NOSYS) => {}
            result => return result.map_err(io::Error::from),
        }
    }
    if is_there(to) {
        return Err(ErrorKind::AlreadyExists.into());
    }
    fs::rename(from, to)
}

/// Copies a file, or a folder with all that is in it. The copy gets its name when it is complete.
fn copy(from: &Path, to: &Path) -> Outcome<()> {
    let folder = to.parent().unwrap_or(Path::new(""));
    let place = tempfile::Builder::new().prefix(".text-editor-").tempdir_in(folder);
    let place = place.map_err(|error| said(folder, &error))?;
    let new = place.path().join("copy");
    let data = copy_whole(from, &new)?;
    rename(&new, to).map_err(|error| said(to, &error))?;
    look_like(to, &data);
    Ok(())
}

fn copy_whole(from: &Path, to: &Path) -> Outcome<Metadata> {
    let said = |error: io::Error| said(from, &error);
    let data = fs::symlink_metadata(from).map_err(said)?;
    if data.is_symlink() {
        link(&fs::read_link(from).map_err(said)?, to, from.is_dir()).map_err(said)?;
    } else if data.is_dir() {
        fs::create_dir(to).map_err(said)?;
        for entry in fs::read_dir(from).map_err(said)? {
            let entry = entry.map_err(said)?;
            let new = to.join(entry.file_name());
            let data = copy_whole(&entry.path(), &new)?;
            look_like(&new, &data);
        }
    } else if data.is_file() {
        fs::copy(from, to).map_err(said)?;
    } else {
        return Err(format!("{} is not a file", from.display()));
    }
    Ok(data)
}

/// Gives a copy the rights and the time of its original, as far as the disk can.
fn look_like(path: &Path, data: &Metadata) {
    // On Windows, the copy of a file has both, and a folder cannot be opened.
    if cfg!(windows) || data.is_symlink() {
        return;
    }
    if let (Ok(file), Ok(time)) = (fs::File::open(path), data.modified()) {
        let _ = file.set_modified(time);
    }
    let _ = fs::set_permissions(path, data.permissions());
}

#[cfg(unix)]
fn link(target: &Path, path: &Path, _: bool) -> io::Result<()> {
    std::os::unix::fs::symlink(target, path)
}

#[cfg(windows)]
fn link(target: &Path, path: &Path, is_folder: bool) -> io::Result<()> {
    use std::os::windows::fs::{symlink_dir, symlink_file};
    if is_folder { symlink_dir(target, path) } else { symlink_file(target, path) }
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;

    /// A folder for files, one for the bin beside it, and the works.
    struct Place {
        root: TempDir,
        works: Works,
    }

    impl Place {
        /// Makes files with their name as the text, and folders for the names with a slash at the
        /// end.
        fn new(names: &[&str]) -> Self {
            let root = tempfile::tempdir().unwrap();
            let bin = Bin::at(root.path().join("bin"));
            let place = Self { root, works: Works::new(bin) };
            fs::create_dir(place.at("")).unwrap();
            for name in names {
                if name.ends_with('/') {
                    fs::create_dir_all(place.at(name)).unwrap();
                } else {
                    fs::write(place.at(name), name).unwrap();
                }
            }
            place
        }

        fn at(&self, name: &str) -> PathBuf {
            let folder = dunce::canonicalize(self.root.path()).unwrap().join("files");
            name.split('/')
                .filter(|part| !part.is_empty())
                .fold(folder, |path, part| path.join(part))
        }

        fn path(&self, name: &str) -> String {
            text(&self.at(name))
        }

        fn paths(&self, names: &[&str]) -> Vec<String> {
            names.iter().map(|name| self.path(name)).collect()
        }

        /// All files with their text, and the folders with a slash.
        fn tree(&self) -> Vec<String> {
            fn add(folder: &Path, start: &str, tree: &mut Vec<String>) {
                for entry in fs::read_dir(folder).unwrap() {
                    let entry = entry.unwrap();
                    let name = format!("{start}{}", entry.file_name().to_string_lossy());
                    if entry.file_type().unwrap().is_dir() {
                        tree.push(format!("{name}/"));
                        add(&entry.path(), &format!("{name}/"), tree);
                    } else {
                        let text = fs::read_to_string(entry.path()).unwrap();
                        tree.push(if text == name { name } else { format!("{name}={text}") });
                    }
                }
            }
            let mut tree = Vec::new();
            add(&self.at(""), "", &mut tree);
            tree.sort();
            tree
        }

        fn plan(&self, work: &Work) -> Result<Vec<Step>, String> {
            match self.works.plan(work) {
                Ok(Answer::Plan(steps)) => Ok(steps),
                Err(Problem::System(reason)) => Err(reason.replace(&self.path(""), "")),
                other => panic!("{other:?}"),
            }
        }

        /// Plans and does a work, and returns its number.
        fn run(&self, work: &Work) -> u64 {
            let steps = self.plan(work).unwrap();
            match self.works.run(&steps) {
                Ok(Answer::Worked { work, problem: None }) => work,
                other => panic!("{other:?}"),
            }
        }

        fn copy(&self, names: &[&str], to: &str) -> Work {
            Work::Copy { paths: self.paths(names), to: self.path(to) }
        }

        fn moved(&self, names: &[&str], to: &str) -> Work {
            Work::Move { paths: self.paths(names), to: self.path(to) }
        }

        fn delete(&self, names: &[&str]) -> Work {
            Work::Delete { paths: self.paths(names) }
        }

        fn rename(&self, names: &[(&str, &str)]) -> Work {
            let names = names.iter().map(|(path, name)| (self.path(path), (*name).to_owned()));
            Work::Rename { names: names.collect() }
        }

        /// Does a work, compares the files after it, and compares them again after an undo.
        fn there_and_back(&self, work: &Work, after: &[&str]) {
            let before = self.tree();
            let number = self.run(work);
            assert_eq!(self.tree(), after);
            assert_eq!(self.works.take_back(number), Ok(Answer::Done));
            assert_eq!(self.tree(), before);
        }
    }

    #[test]
    fn a_plan_names_each_step_and_changes_nothing() {
        let place = Place::new(&["a", "b", "sub/"]);
        let steps = place.plan(&place.copy(&["a", "b"], "sub")).unwrap();
        let copy = |from: &str, to: &str| Step::Copy { from: place.path(from), to: place.path(to) };
        assert_eq!(steps, [copy("a", "sub/a"), copy("b", "sub/b")]);
        let steps = place.plan(&place.moved(&["a"], "c")).unwrap();
        assert_eq!(steps, [Step::Move { from: place.path("a"), to: place.path("c") }]);
        let steps = place.plan(&place.delete(&["sub"])).unwrap();
        assert_eq!(steps, [Step::Delete { path: place.path("sub") }]);
        assert_eq!(place.tree(), ["a", "b", "sub/"]);
        assert!(!place.root.path().join("bin").exists());
    }

    #[test]
    fn copies_go_with_all_that_is_in_them_and_come_back() {
        let place = Place::new(&["a", "sub/", "sub/x", "sub/deep/", "to/"]);
        let after = [
            "a",
            "sub/",
            "sub/deep/",
            "sub/x",
            "to/",
            "to/a=a",
            "to/sub/",
            "to/sub/deep/",
            "to/sub/x=sub/x",
        ];
        place.there_and_back(&place.copy(&["a", "sub"], "to"), &after);
        let after = ["a", "b=a", "sub/", "sub/deep/", "sub/x", "to/"];
        place.there_and_back(&place.copy(&["a"], "b"), &after);
    }

    #[test]
    fn a_copy_has_the_time_and_the_rights_of_the_original() {
        let place = Place::new(&["sub/", "sub/a"]);
        let time = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
        let file = fs::File::options().write(true).open(place.at("sub/a")).unwrap();
        file.set_modified(time).unwrap();
        let mut rights = file.metadata().unwrap().permissions();
        rights.set_readonly(true);
        file.set_permissions(rights).unwrap();
        drop(file);
        place.run(&place.copy(&["sub"], "new"));
        let copy = fs::metadata(place.at("new/a")).unwrap();
        assert!(copy.permissions().readonly());
        assert_eq!(copy.modified().unwrap(), time);
    }

    #[cfg(unix)]
    #[test]
    fn links_are_copied_as_links_and_only_files_can_be_copied() {
        let place = Place::new(&["sub/"]);
        link(Path::new("gone"), &place.at("sub/link"), false).unwrap();
        place.run(&place.copy(&["sub"], "new"));
        assert_eq!(fs::read_link(place.at("new/link")).unwrap(), Path::new("gone"));
        let _socket = std::os::unix::net::UnixListener::bind(place.at("sub/socket")).unwrap();
        let steps = place.plan(&place.copy(&["sub"], "other")).unwrap();
        let problem = place.works.run(&steps);
        assert!(matches!(&problem, Err(Problem::System(text)) if text.ends_with("is not a file")));
        assert!(!place.at("other").exists(), "nothing stays of a copy that failed");
        assert_eq!(fs::read_dir(place.at("")).unwrap().count(), 2);
    }

    #[test]
    fn moves_go_into_a_folder_or_to_a_new_name() {
        let place = Place::new(&["a", "sub/", "sub/x", "to/"]);
        let after = ["to/", "to/a=a", "to/sub/", "to/sub/x=sub/x"];
        // The folder already takes the file in it along.
        place.there_and_back(&place.moved(&["a", "sub", "sub/x"], "to"), &after);
        place.there_and_back(&place.moved(&["sub"], "b"), &["a", "b/", "b/x=sub/x", "to/"]);
    }

    #[cfg(unix)]
    #[test]
    fn a_move_to_another_disk_leaves_the_original_in_the_bin() {
        use std::os::unix::fs::MetadataExt;

        let place = Place::new(&["a", "sub/", "sub/x"]);
        let Ok(other) = tempfile::tempdir_in("/dev/shm") else { return };
        let disk = |path: &Path| fs::metadata(path).unwrap().dev();
        if disk(other.path()) == disk(place.root.path()) {
            return;
        }
        let to = other.path().join("to");
        fs::create_dir(&to).unwrap();
        let number = place.run(&Work::Move { paths: place.paths(&["a", "sub"]), to: text(&to) });
        assert_eq!(place.tree(), Vec::<String>::new());
        assert_eq!(fs::read_to_string(to.join("sub/x")).unwrap(), "sub/x");

        // The copy cannot go into the bin of the first disk. It stays, and so does the undo.
        assert!(place.works.take_back(number).is_err());
        assert_eq!(place.tree(), ["sub/", "sub/x"]);
        assert_eq!(fs::read_to_string(to.join("sub/x")).unwrap(), "sub/x");
        let bin = Arc::new(Bin::at(other.path().join("bin")));
        let works = Works { bin, done: place.works.done.clone() };
        assert_eq!(works.take_back(number), Ok(Answer::Done));
        assert_eq!(place.tree(), ["a", "sub/", "sub/x"]);
        assert_eq!(fs::read_dir(&to).unwrap().count(), 0);
        assert!(other.path().join("bin/files/sub/x").exists());
    }

    #[test]
    fn names_can_change_places_and_go_in_a_circle() {
        let place = Place::new(&["a", "b", "c", "d"]);
        let work = place.rename(&[("a", "b"), ("b", "a")]);
        place.there_and_back(&work, &["a=b", "b=a", "c", "d"]);
        let work = place.rename(&[("a", "b"), ("b", "c"), ("c", "e")]);
        place.there_and_back(&work, &["b=a", "c=b", "d", "e=c"]);
    }

    #[test]
    fn a_folder_and_what_is_in_it_get_new_names_together() {
        let place = Place::new(&["sub/", "sub/x"]);
        let work = place.rename(&[("sub", "new"), ("sub/x", "y")]);
        place.there_and_back(&work, &["new/", "new/y=sub/x"]);
        place.there_and_back(&place.rename(&[("sub", "SUB")]), &["SUB/", "SUB/x=sub/x"]);
    }

    /// Some folders tell large and small letters apart, also on Windows.
    #[test]
    fn a_name_in_another_case_does_not_replace_another_file() {
        let place = Place::new(&["a"]);
        place.there_and_back(&place.rename(&[("a", "A")]), &["A=a"]);
        fs::write(place.at("A"), "A").unwrap();
        if place.tree().len() < 2 {
            return;
        }
        let work = place.rename(&[("a", "A")]);
        assert_eq!(place.plan(&work), Err("/A is there already".replace('/', SLASH)));
        assert!(rename(&place.at("a"), &place.at("A")).is_err());
        assert_eq!(place.tree(), ["A", "a"]);
        // Both can change at once, where the system takes them for two names.
        if cfg!(not(windows)) {
            place.there_and_back(&place.rename(&[("a", "A"), ("A", "a")]), &["A=a", "a=A"]);
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_does_not_go_into_itself_through_a_link() {
        let place = Place::new(&["sub/", "sub/deep/", "sub/x"]);
        link(&place.at(""), &place.at("link"), true).unwrap();
        for to in ["sub", "sub/deep", "link/sub/deep"] {
            for work in [place.copy(&["link/sub"], to), place.moved(&["link/sub"], to)] {
                assert_eq!(place.plan(&work), Err("/link/sub cannot go into itself".into()));
            }
        }
        place.run(&place.copy(&["link/sub/x"], "sub/deep"));
        assert_eq!(fs::read_to_string(place.at("sub/deep/x")).unwrap(), "sub/x");
    }

    #[test]
    fn deleted_files_go_to_the_bin_and_all_come_back() {
        let place = Place::new(&["a.txt", "b", "sub/", "sub/a.txt", "sub/b"]);
        let work = place.delete(&["a.txt", "sub", "sub/b"]);
        place.there_and_back(&work, &["b"]);
        // Two files with the same name fit into the bin.
        place.there_and_back(&place.delete(&["a.txt", "sub/a.txt"]), &["b", "sub/", "sub/b"]);
    }

    #[test]
    fn a_new_folder_comes_with_those_above_it() {
        let place = Place::new(&["a"]);
        let make = |name| Work::MakeFolder { path: place.path(name) };
        place.there_and_back(&make("x/y"), &["a", "x/", "x/y/"]);
        assert_eq!(place.plan(&make("a")), Err("/a is there already".replace('/', SLASH)));
        // An undo keeps what has come into the folder.
        let number = place.run(&make("x"));
        fs::write(place.at("x/new"), "x/new").unwrap();
        assert!(place.works.take_back(number).is_err());
        assert_eq!(place.tree(), ["a", "x/", "x/new"]);
        fs::remove_file(place.at("x/new")).unwrap();
        assert_eq!(place.works.take_back(number), Ok(Answer::Done));
    }

    const SLASH: &str = std::path::MAIN_SEPARATOR_STR;

    #[test]
    fn a_plan_says_what_is_in_the_way() {
        let place = Place::new(&["a", "b", "sub/", "sub/a", "to/"]);
        let problem = |work: &Work| place.plan(work).unwrap_err().replace(SLASH, "/");
        for (work, reason) in [
            (place.copy(&["a"], "b"), "/b is there already"),
            (place.copy(&["a"], "sub"), "/sub/a is there already"),
            (place.moved(&["a"], ""), "/a is there already"),
            (place.copy(&["a", "sub/a"], "to"), "Two of them would become /to/a"),
            (place.copy(&["a", "b"], "new"), "There is no folder /new"),
            (place.copy(&["a"], "new/a"), "There is no folder /new"),
            (place.copy(&["sub"], "sub"), "/sub cannot go into itself"),
            (place.moved(&["sub"], "sub/new"), "/sub cannot go into itself"),
            (place.rename(&[("a", "b")]), "/b is there already"),
            (place.rename(&[("a", "c"), ("b", "c")]), "Two of them would become /c"),
            (place.rename(&[("a", "")]), "\u{201c}\u{201d} cannot be a name"),
            (place.rename(&[("a", "..")]), "\u{201c}..\u{201d} cannot be a name"),
            (place.rename(&[("a", "to/a")]), "\u{201c}to/a\u{201d} cannot be a name"),
        ] {
            assert_eq!(problem(&work), reason, "{work:?}");
        }
        assert!(problem(&place.delete(&["gone"])).starts_with("/gone: "));
        assert_eq!(place.tree(), ["a", "b", "sub/", "sub/a", "to/"]);
    }

    #[test]
    fn the_bin_does_not_take_itself() {
        let place = Place::new(&["a"]);
        place.run(&place.delete(&["a"]));
        let root = dunce::canonicalize(place.root.path()).unwrap();
        for path in [root.join("bin"), root.clone()] {
            let work = Work::Delete { paths: vec![text(&path)] };
            assert!(place.plan(&work).unwrap_err().contains("recycle bin"), "{path:?}");
        }
    }

    #[test]
    fn a_work_that_fails_half_way_goes_back() {
        let place = Place::new(&["a", "b", "to/"]);
        // A file cannot have a folder in it.
        let steps = [
            Step::Move { from: place.path("a"), to: place.path("c") },
            Step::Delete { path: place.path("to") },
            Step::MakeFolder { path: place.path("b/x") },
        ];
        assert!(place.works.run(&steps).is_err());
        assert_eq!(place.tree(), ["a", "b", "to/"]);
    }

    #[test]
    fn copies_that_are_done_stay_when_a_later_one_fails() {
        let place = Place::new(&["a", "to/"]);
        fs::write(place.at("b"), "b").unwrap();
        let steps = place.plan(&place.copy(&["a", "b"], "to")).unwrap();
        // The second one becomes something that cannot be copied after the check has seen it.
        let mut steps = steps;
        steps.push(Step::MakeFolder { path: place.path("b/x") });
        let Ok(Answer::Worked { work, problem: Some(_) }) = place.works.run(&steps) else {
            panic!("the last step fails")
        };
        assert_eq!(place.tree(), ["a", "b", "to/", "to/a=a", "to/b=b"]);
        assert_eq!(place.works.take_back(work), Ok(Answer::Done));
        assert_eq!(place.tree(), ["a", "b", "to/"]);
    }

    #[test]
    fn an_undo_keeps_what_came_later_and_can_be_tried_again() {
        let place = Place::new(&["a", "b"]);
        let number = place.run(&place.delete(&["a", "b"]));
        fs::write(place.at("a"), "new").unwrap();
        let problem = place.works.take_back(number).unwrap_err();
        assert!(matches!(&problem, Problem::System(text) if text.ends_with("is there already")));
        assert_eq!(place.tree(), ["a=new", "b"]);
        fs::remove_file(place.at("a")).unwrap();
        assert_eq!(place.works.take_back(number), Ok(Answer::Done));
        assert_eq!(place.tree(), ["a", "b"]);
        assert!(place.works.take_back(number).is_err(), "it is done only once");
    }
}
