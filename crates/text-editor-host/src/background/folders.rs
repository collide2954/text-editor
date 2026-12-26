//! The folders of one plugin in the downloads folder. Another person can have chosen all names in
//! them, so each name is changed until it is safe, and no link leads out of a folder.

use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::fs::{self, OpenOptions};
use std::io::{self, ErrorKind, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};

use cap_std::ambient_authority;
use cap_std::fs::{Dir, OpenOptions as Options};
use text_editor_interface::{FolderId, LARGEST_PART, MOST_FOLDER_FILES, PlannedFile};

use super::files::{MOST_NAMES, create_private, is_unsafe, mark, read, safe_name, split};

/// The space on the disk that a plugin leaves free, in bytes.
const RESERVE: u64 = 500 * 1000 * 1000;
/// The maximum number of files in all open folders.
const MOST_FILES: usize = 4 * MOST_FOLDER_FILES;
/// The maximum number of folders in a path, and the maximum length of a path in bytes.
const MOST_PARENTS: usize = 32;
const LONGEST_PATH: usize = 3000;
/// The number of files that are open in the system at the same time.
const MOST_HANDLES: usize = 32;
/// The end of the name of a file that is not complete.
const PART: &str = ".part";

/// A file in one of the folders.
pub type Slot = (FolderId, usize);

/// The size of a file on the disk, and whether it is complete.
pub type State = (Option<u64>, bool);

/// A folder that has just been opened.
#[derive(Debug)]
pub struct New {
    pub id: FolderId,
    pub name: String,
    pub files: Vec<State>,
    pub free: u64,
}

#[derive(Debug)]
pub struct Folders {
    /// The folder with one record for each folder of the plugin.
    records: PathBuf,
    open: BTreeMap<FolderId, Folder>,
    last: u32,
    /// The files that are open in the system. The last one was used last.
    handles: VecDeque<(Slot, fs::File)>,
    space: fn(&Path) -> io::Result<u64>,
}

#[derive(Debug)]
struct Folder {
    downloads: PathBuf,
    name: String,
    /// Whether there is only one file, which is directly in the downloads folder.
    is_single: bool,
    files: Vec<Planned>,
    record: Record,
}

#[derive(Debug)]
struct Planned {
    /// The path in the folder, with `/` between the names.
    path: String,
    size: u64,
    /// Whether it has content that the disk can lose.
    is_dirty: bool,
}

impl Folders {
    pub fn new(records: PathBuf) -> Self {
        let space = |path: &Path| fs4::available_space(path);
        let (open, handles) = (BTreeMap::new(), VecDeque::new());
        Self { records, open, last: 0, handles, space }
    }

    pub fn open(
        &mut self,
        downloads: &Path,
        name: &str,
        files: &[PlannedFile],
        is_known: bool,
    ) -> io::Result<New> {
        let count =
            files.len() + self.open.values().map(|folder| folder.files.len()).sum::<usize>();
        if files.len() > MOST_FOLDER_FILES || count > MOST_FILES {
            return Err(io::Error::other("There are too many files"));
        }
        let is_single = files.len() == 1 && files[0].path.is_empty();
        let paths = if is_single { Vec::new() } else { plan(files)? };
        fs::create_dir_all(downloads)?;
        let free = (self.space)(downloads)?.saturating_sub(RESERVE);
        let (name, record) = if is_known {
            if self.open.values().any(|folder| folder.name == name) {
                return Err(io::Error::other(format!("{name} is already open")));
            }
            (name.to_owned(), Record::read(&self.records, name)?)
        } else if free == 0 {
            return Err(almost_full());
        } else {
            create_private(&self.records)?;
            claim(downloads, &self.records, &safe_name(name), is_single)?
        };
        let paths = if is_single { vec![name.clone()] } else { paths };
        let files = paths.into_iter().zip(files);
        let files = files.map(|(path, file)| Planned { path, size: file.size, is_dirty: false });
        let files = files.collect();
        let folder = Folder { downloads: downloads.to_owned(), name, is_single, files, record };
        let (name, states) = (folder.name.clone(), folder.states()?);
        self.last += 1;
        let id = FolderId(self.last);
        self.open.insert(id, folder);
        Ok(New { id, name, files: states, free })
    }

    /// Reads a part of a file. The result is empty if the file is not there.
    pub fn read(&mut self, slot: Slot, start: u64, length: u32) -> io::Result<Vec<u8>> {
        let handle = self.handle(slot, false)?;
        handle.map_or_else(|| Ok(Vec::new()), |file| read(file, start, length))
    }

    /// Writes content at a position, and creates the file if it is not there.
    pub fn write(&mut self, slot: Slot, start: u64, content: &[u8]) -> io::Result<()> {
        let folder = self.open.get(&slot.0).ok_or(ErrorKind::NotFound)?;
        let end = start.checked_add(content.len() as u64);
        if content.len() > LARGEST_PART || end.is_none_or(|end| end > folder.files[slot.1].size) {
            return Err(io::Error::other("The plugin wrote outside of a file"));
        }
        if (self.space)(&folder.downloads)? < RESERVE + content.len() as u64 {
            return Err(almost_full());
        }
        let file = self.handle(slot, true)?.ok_or(ErrorKind::NotFound)?;
        file.seek(SeekFrom::Start(start))?;
        file.write_all(content)?;
        if let Some(folder) = self.open.get_mut(&slot.0) {
            folder.files[slot.1].is_dirty = true;
        }
        Ok(())
    }

    /// Returns an open file, or `None` if it is not there and `creates` is not set.
    fn handle(&mut self, slot: Slot, creates: bool) -> io::Result<Option<&mut fs::File>> {
        let found = self.handles.iter().position(|(open, _)| *open == slot);
        let handle = if let Some(handle) = found.and_then(|place| self.handles.remove(place)) {
            handle
        } else {
            let folder = self.open.get_mut(&slot.0).ok_or(ErrorKind::NotFound)?;
            let Some(file) = folder.file(slot.1, creates)? else { return Ok(None) };
            (slot, file)
        };
        if self.handles.len() >= MOST_HANDLES {
            self.handles.pop_front();
        }
        self.handles.push_back(handle);
        Ok(self.handles.back_mut().map(|(_, file)| file))
    }

    /// Renames a complete file to its final name, and returns its path.
    pub fn finish(&mut self, slot: Slot) -> io::Result<PathBuf> {
        self.handles.retain(|(open, _)| *open != slot);
        self.open.get_mut(&slot.0).ok_or(ErrorKind::NotFound)?.finish(slot.1)
    }

    /// Waits until the disk has all content of a folder.
    pub fn sync(&mut self, id: FolderId) -> io::Result<()> {
        let count = self.open.get(&id).ok_or(ErrorKind::NotFound)?.files.len();
        for index in 0..count {
            if !self.open.get(&id).is_some_and(|folder| folder.files[index].is_dirty) {
                continue;
            }
            if let Some(file) = self.handle((id, index), false)? {
                file.sync_all()?;
            }
            if let Some(folder) = self.open.get_mut(&id) {
                folder.files[index].is_dirty = false;
            }
        }
        self.open.get_mut(&id).ok_or(ErrorKind::NotFound)?.sync()
    }

    pub fn has(&self, id: FolderId) -> bool {
        self.open.contains_key(&id)
    }

    pub fn close(&mut self, id: FolderId) {
        self.handles.retain(|(slot, _)| slot.0 != id);
        self.open.remove(&id);
    }

    /// Deletes the files that the plugin has created in a folder, and closes it.
    pub fn delete(&mut self, id: FolderId) -> io::Result<()> {
        self.handles.retain(|(slot, _)| slot.0 != id);
        self.open.remove(&id).ok_or(ErrorKind::NotFound)?.delete()
    }
}

fn almost_full() -> io::Error {
    let left = RESERVE / 1_000_000;
    io::Error::other(format!("The disk is almost full, so the last {left} MB stay free"))
}

fn strange(path: &str) -> io::Error {
    io::Error::other(format!("{path} in the downloads folder does not belong to the plugin"))
}

impl Folder {
    /// Opens the folder that contains the paths of the files. Returns `None` if it is not there.
    fn base(&self, creates: bool) -> io::Result<Option<Dir>> {
        let root = Dir::open_ambient_dir(&self.downloads, ambient_authority())?;
        if self.is_single {
            return Ok(Some(root));
        }
        match root.symlink_metadata(&self.name) {
            // A link is not a folder here.
            Ok(data) if data.is_dir() => {}
            Ok(_) => return Err(strange(&self.name)),
            Err(error) if error.kind() == ErrorKind::NotFound => {
                if !creates {
                    return Ok(None);
                }
                root.create_dir(&self.name)?;
            }
            Err(error) => return Err(error),
        }
        root.open_dir(&self.name).map(Some)
    }

    /// Returns the size of a file with one of its two names, if it can belong to the plugin. In a
    /// folder of the plugin, the user can add a missing file from elsewhere. A single file needs its
    /// entry in the record.
    fn size(&self, base: &Dir, name: &str) -> io::Result<Option<u64>> {
        match base.symlink_metadata(name) {
            Ok(data) if data.is_file() && (!self.is_single || self.record.has(name)) => {
                Ok(Some(data.len()))
            }
            Ok(_) => Err(strange(name)),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// Returns the name that a file has now, or `None` if it is not there.
    fn current(&self, base: &Dir, path: &str) -> io::Result<Option<(String, State)>> {
        let part = format!("{path}{PART}");
        if let Some(size) = self.size(base, &part)? {
            return Ok(Some((part, (Some(size), false))));
        }
        let size = self.size(base, path)?;
        Ok(size.map(|size| (path.to_owned(), (Some(size), true))))
    }

    /// Returns the state of each file. A file is missing if something else has its name.
    fn states(&self) -> io::Result<Vec<State>> {
        let missing = (None, false);
        let Some(base) = self.base(false)? else { return Ok(vec![missing; self.files.len()]) };
        let mut parents = HashMap::new();
        let state = |file: &Planned| {
            let parent = file.path.rsplit_once('/').map(|(parent, _)| parent.to_owned());
            let is_there = parent.is_none_or(|parent| {
                let check = || has_folders(&base, &file.path).unwrap_or(false);
                *parents.entry(parent).or_insert_with(check)
            });
            let current = is_there.then(|| self.current(&base, &file.path).ok().flatten());
            current.flatten().map_or(missing, |(_, state)| state)
        };
        Ok(self.files.iter().map(state).collect())
    }

    /// Opens a file. Returns `None` if it is not there and `creates` is not set.
    fn file(&mut self, index: usize, creates: bool) -> io::Result<Option<fs::File>> {
        let Some(base) = self.base(creates)? else { return Ok(None) };
        let path = self.files[index].path.clone();
        if creates {
            self.create_folders(&base, &path)?;
        } else if !has_folders(&base, &path)? {
            return Ok(None);
        }
        if let Some((name, _)) = self.current(&base, &path)? {
            let file = match base.open_with(&name, Options::new().read(true).write(true)) {
                Err(error) if error.kind() == ErrorKind::PermissionDenied => base.open(&name)?,
                file => file?,
            };
            return Ok(Some(file.into_std()));
        }
        if creates { self.create(&base, &format!("{path}{PART}")).map(Some) } else { Ok(None) }
    }

    /// Creates a file, which belongs to the plugin from then on.
    fn create(&mut self, base: &Dir, name: &str) -> io::Result<fs::File> {
        self.record.add(name)?;
        if self.is_single {
            self.record.sync()?;
        }
        match base.open_with(name, Options::new().read(true).write(true).create_new(true)) {
            Ok(file) => {
                let file = file.into_std();
                // A disk that does not support gaps still takes the content.
                #[cfg(windows)]
                let _ = super::sparse::allow_gaps(&file);
                Ok(file)
            }
            Err(error) => {
                self.record.remove(name)?;
                let exists = error.kind() == ErrorKind::AlreadyExists;
                Err(if exists { strange(name) } else { error })
            }
        }
    }

    /// Creates the folders of a path.
    fn create_folders(&mut self, base: &Dir, path: &str) -> io::Result<()> {
        for (end, _) in path.match_indices('/') {
            let folder = &path[..end];
            match base.symlink_metadata(folder) {
                Ok(data) if data.is_dir() => {}
                Ok(_) => return Err(strange(folder)),
                Err(error) if error.kind() == ErrorKind::NotFound => {
                    self.record.add(&format!("{folder}/"))?;
                    base.create_dir(folder)?;
                }
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    fn finish(&mut self, index: usize) -> io::Result<PathBuf> {
        let Planned { path, size, .. } = &self.files[index];
        let (path, is_empty) = (path.clone(), *size == 0);
        let part = format!("{path}{PART}");
        // Only an empty file is complete without content.
        let file = self.file(index, is_empty)?.ok_or(ErrorKind::NotFound)?;
        let base = self.base(false)?.ok_or(ErrorKind::NotFound)?;
        let place = if self.is_single { PathBuf::new() } else { self.name.clone().into() };
        let place = self.downloads.join(place);
        if self.size(&base, &part)?.is_none() {
            return Ok(place.join(path));
        }
        file.sync_all()?;
        drop(file);
        mark(&place.join(&part));
        // A new file reserves the name. An earlier try can have left it behind.
        let is_left = self.record.has(&path) && self.size(&base, &path)? == Some(0);
        if !is_left {
            drop(self.create(&base, &path)?);
        }
        base.rename(&part, &base, &path)?;
        self.record.remove(&part)?;
        if self.is_single {
            self.record.sync()?;
        }
        self.files[index].is_dirty = true;
        Ok(place.join(path))
    }

    /// Writes the record and the names of the files to the disk.
    fn sync(&mut self) -> io::Result<()> {
        self.record.sync()?;
        #[cfg(unix)]
        if let Some(base) = self.base(false)? {
            let folders = std::mem::take(&mut self.record.changed);
            for folder in &folders {
                match base.open(if folder.is_empty() { "." } else { folder }) {
                    Err(error) if error.kind() == ErrorKind::NotFound => {}
                    folder => folder?.sync_all()?,
                }
            }
        }
        Ok(())
    }

    fn delete(self) -> io::Result<()> {
        let Some(base) = self.base(false)? else { return self.record.delete() };
        let (mut folders, files): (Vec<_>, Vec<_>) =
            self.record.names.iter().partition(|name| name.ends_with('/'));
        let mut result = Ok(());
        for file in files {
            // A link or a folder with this name is not from the plugin.
            let is_own = has_folders(&base, file)? && {
                base.symlink_metadata(file).is_ok_and(|data| data.is_file())
            };
            if is_own && let Err(error) = base.remove_file(file) {
                result = result.and(Err(error));
            }
        }
        // The deepest folders are first. A folder with another file stays.
        folders.sort_by_key(|folder| std::cmp::Reverse(folder.len()));
        for folder in folders {
            if has_folders(&base, folder)? {
                let _ = base.remove_dir(folder.trim_end_matches('/'));
            }
        }
        drop(base);
        if !self.is_single {
            let _ = Dir::open_ambient_dir(&self.downloads, ambient_authority())
                .and_then(|root| root.remove_dir(&self.name));
        }
        result.and_then(|()| self.record.delete())
    }
}

/// Whether all folders of a path are there. A link in the path is an error.
fn has_folders(base: &Dir, path: &str) -> io::Result<bool> {
    for (end, _) in path.match_indices('/') {
        match base.symlink_metadata(&path[..end]) {
            Ok(data) if data.is_dir() => {}
            Ok(_) => return Err(strange(&path[..end])),
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(error),
        }
    }
    Ok(true)
}

/// The names of the files and folders that the plugin has created in a folder. Its file has one line
/// for each change, `+` for a new name and `-` for one that is gone.
#[derive(Debug)]
struct Record {
    path: PathBuf,
    file: fs::File,
    names: HashSet<String>,
    /// The folders with new names that the disk can lose.
    changed: HashSet<String>,
}

impl Record {
    fn create(folder: &Path, name: &str) -> io::Result<Self> {
        let path = folder.join(name);
        let file = OpenOptions::new().append(true).create_new(true).open(&path)?;
        Ok(Self { path, file, names: HashSet::new(), changed: HashSet::new() })
    }

    /// Opens the record of a folder that the plugin has created.
    fn read(folder: &Path, name: &str) -> io::Result<Self> {
        let is_name =
            matches!(Path::new(name).components().collect::<Vec<_>>()[..], [Component::Normal(_)]);
        let is_plain = is_name && !name.chars().any(|one| is_unsafe(one) || "/\\".contains(one));
        let path = folder.join(name);
        if !is_plain || !path.is_file() {
            return Err(strange(name));
        }
        let (text, mut names) = (fs::read_to_string(&path)?, HashSet::new());
        for line in text.lines() {
            match (line.strip_prefix('+'), line.strip_prefix('-')) {
                (Some(name), _) => _ = names.insert(name.to_owned()),
                (_, Some(name)) => _ = names.remove(name),
                _ => {}
            }
        }
        let mut file = OpenOptions::new().append(true).open(&path)?;
        if !text.is_empty() && !text.ends_with('\n') {
            // A crash can cut the last line.
            file.write_all(b"\n")?;
        }
        Ok(Self { path, file, names, changed: HashSet::new() })
    }

    fn has(&self, name: &str) -> bool {
        self.names.contains(name)
    }

    fn add(&mut self, name: &str) -> io::Result<()> {
        if self.names.insert(name.to_owned()) {
            self.file.write_all(format!("+{name}\n").as_bytes())?;
        }
        self.change(name);
        Ok(())
    }

    fn remove(&mut self, name: &str) -> io::Result<()> {
        if self.names.remove(name) {
            self.file.write_all(format!("-{name}\n").as_bytes())?;
        }
        self.change(name);
        Ok(())
    }

    fn change(&mut self, name: &str) {
        let parent = name.trim_end_matches('/').rsplit_once('/').map_or("", |(parent, _)| parent);
        if !self.changed.contains(parent) {
            self.changed.insert(parent.to_owned());
        }
    }

    fn sync(&self) -> io::Result<()> {
        self.file.sync_all()
    }

    fn delete(self) -> io::Result<()> {
        drop(self.file);
        fs::remove_file(self.path)
    }
}

/// Creates a folder with the name, or with a number after it if the name is in use. A single file only
/// gets its name.
fn claim(
    downloads: &Path,
    records: &Path,
    name: &str,
    is_single: bool,
) -> io::Result<(String, Record)> {
    let is_used = |name: &str| match fs::symlink_metadata(downloads.join(name)) {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        result => result.map(|_| true),
    };
    for number in 1..MOST_NAMES {
        let name = numbered(name, number);
        if is_used(&name)? || (is_single && is_used(&format!("{name}{PART}"))?) {
            continue;
        }
        let record = match Record::create(records, &name) {
            Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
            record => record?,
        };
        match if is_single { Ok(()) } else { fs::create_dir(downloads.join(&name)) } {
            Ok(()) => return Ok((name, record)),
            Err(error) => {
                record.delete()?;
                if error.kind() != ErrorKind::AlreadyExists {
                    return Err(error);
                }
            }
        }
    }
    Err(ErrorKind::AlreadyExists.into())
}

/// Returns a name with a number before the extension. The first one stays as it is.
fn numbered(name: &str, number: u32) -> String {
    if number < 2 {
        return name.to_owned();
    }
    let (stem, extension) = split(name);
    format!("{stem} ({number}){extension}")
}

/// Returns a safe path for each file. The same list always has the same result.
fn plan(files: &[PlannedFile]) -> io::Result<Vec<String>> {
    let mut names = Names::default();
    let mut folders: HashMap<(String, &str), String> = HashMap::new();
    let mut paths = Vec::new();
    for file in files {
        let (last, parents) = file.path.split_last().ok_or(ErrorKind::InvalidInput)?;
        if parents.len() > MOST_PARENTS {
            return Err(io::Error::other("The files are in too many folders"));
        }
        let mut path = String::new();
        for parent in parents {
            path = match folders.entry((path, parent)) {
                Entry::Occupied(known) => known.get().clone(),
                Entry::Vacant(new) => {
                    let path = names.take(&new.key().0, &safe_name(parent), false);
                    new.insert(path).clone()
                }
            };
        }
        let path = names.take(&path, &safe_name(last), true);
        if path.len() > LONGEST_PATH {
            return Err(io::Error::other("The names of the files are too long"));
        }
        paths.push(path);
    }
    Ok(paths)
}

/// The names in a folder that are in use. On Windows, names that differ only in case mean the same
/// file.
#[derive(Default)]
struct Names {
    used: HashSet<String>,
    /// The next number for each name.
    numbers: HashMap<String, u32>,
}

impl Names {
    /// Returns the path of a new name. A file also has a name for the time until it is complete.
    fn take(&mut self, parent: &str, name: &str, is_file: bool) -> String {
        let join = |name: &str| {
            if parent.is_empty() { name.to_owned() } else { format!("{parent}/{name}") }
        };
        let number = self.numbers.entry(folded(&join(name))).or_insert(1);
        loop {
            let path = join(&numbered(name, *number));
            *number += 1;
            let key = folded(&path);
            let part = is_file.then(|| format!("{key}{PART}"));
            let is_free = |key: &String| !self.used.contains(key);
            if is_free(&key) && part.as_ref().is_none_or(is_free) {
                self.used.extend([key].into_iter().chain(part));
                return path;
            }
        }
    }
}

/// Returns the same text for names that differ only in case.
fn folded(name: &str) -> String {
    name.to_uppercase().to_lowercase()
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    use tempfile::TempDir;

    use super::*;

    fn file(path: &[&str], size: u64) -> PlannedFile {
        PlannedFile { path: path.iter().map(|name| (*name).to_owned()).collect(), size }
    }

    /// The downloads folder and the records of a plugin.
    struct Place {
        folder: TempDir,
        folders: Folders,
    }

    impl Place {
        fn new() -> Self {
            let folder = tempfile::tempdir().unwrap();
            let folders = Folders::new(folder.path().join("records"));
            let place = Self { folder, folders };
            fs::create_dir(place.path("")).unwrap();
            place
        }

        fn path(&self, name: &str) -> PathBuf {
            self.folder.path().join("Downloads").join(name)
        }

        fn open(&mut self, name: &str, files: &[PlannedFile], is_known: bool) -> io::Result<New> {
            self.folders.open(&self.path(""), name, files, is_known)
        }

        /// Starts the plugin again.
        fn restart(&mut self) {
            self.folders = Folders::new(self.folder.path().join("records"));
        }

        /// Returns all files in the downloads folder.
        fn all(&self) -> Vec<String> {
            fn list(folder: &Path, start: &str, names: &mut Vec<String>) {
                for entry in fs::read_dir(folder).unwrap() {
                    let entry = entry.unwrap();
                    let name = format!("{start}{}", entry.file_name().to_str().unwrap());
                    if entry.file_type().unwrap().is_dir() {
                        names.push(format!("{name}/"));
                        list(&entry.path(), &format!("{name}/"), names);
                    } else {
                        names.push(name);
                    }
                }
            }
            let mut names = Vec::new();
            list(&self.path(""), "", &mut names);
            names.sort();
            names
        }
    }

    fn reason<T: std::fmt::Debug>(result: io::Result<T>) -> String {
        result.unwrap_err().to_string()
    }

    #[test]
    fn hostile_names_stay_in_the_folder() {
        let files = [
            &["..", "..", "etc", "passwd"][..],
            &["/etc/passwd"],
            &["C:\\Windows\\a.dll"],
            &["con", "nul.txt"],
            &["a", "Read.txt"],
            &["A", "read.txt"],
            &["a", "READ.TXT"],
            &["a", "read.txt.part"],
            &["a", "read.txt"],
            &["a", "Read.txt", "deeper"],
            &["b?"],
            &["b:"],
            &["b\n\u{202e}cod.exe", "x"],
        ];
        let plan = plan(&files.map(|path| file(path, 1))).unwrap();
        assert_eq!(
            plan,
            [
                "File/File/etc/passwd",
                "passwd",
                "a.dll",
                "_con/_nul.txt",
                "a/Read.txt",
                "A (2)/read.txt",
                "a/READ (2).TXT",
                "a/read.txt (2).part",
                "a/read (3).txt",
                "a/Read (4).txt/deeper",
                "b_",
                "b_ (2)",
                "b__cod.exe/x",
            ]
        );
    }

    #[test]
    fn a_list_of_files_has_limits() {
        let deep = vec!["a"; MOST_PARENTS + 2];
        assert_eq!(reason(plan(&[file(&deep, 1)])), "The files are in too many folders");
        let long = "a".repeat(200);
        let long = [long.as_str(); 20];
        assert_eq!(reason(plan(&[file(&long, 1)])), "The names of the files are too long");
        assert!(plan(&[file(&["a"], 1), file(&[], 1)]).is_err());
        let mut place = Place::new();
        let many = vec![file(&["a"], 1); MOST_FOLDER_FILES + 1];
        assert_eq!(reason(place.open("one", &many, false)), "There are too many files");
        // The same name for each file is still fast.
        let new = place.open("one", &many[1..], false).unwrap();
        assert_eq!(new.files.len(), MOST_FOLDER_FILES);
        assert_eq!(place.all(), ["one/"], "a file is created only with content");
    }

    proptest! {
        #[test]
        fn each_file_has_a_path_of_its_own(
            names in prop::collection::vec(prop::collection::vec("[aA.?/ ]{0,3}|\\PC*", 1..4), 1..20)
        ) {
            let files: Vec<_> =
                names.into_iter().map(|path| PlannedFile { path, size: 1 }).collect();
            let paths = plan(&files).unwrap();
            prop_assert_eq!(&paths, &plan(&files).unwrap());
            let mut used = HashSet::new();
            for path in &paths {
                for name in path.split('/') {
                    prop_assert_eq!(name, safe_name(name));
                    prop_assert!(![".", "..", ""].contains(&name));
                }
                prop_assert!(used.insert(folded(path)), "{} is there twice", path);
            }
        }
    }

    #[test]
    fn a_file_is_written_at_any_position() {
        let mut place = Place::new();
        let files = [file(&["a", "b.bin"], 1 << 40), file(&["empty"], 0)];
        let new = place.open("one", &files, false).unwrap();
        assert_eq!((new.name.as_str(), &new.files[..]), ("one", &[(None, false); 2][..]));
        let (first, second) = ((new.id, 0), (new.id, 1));
        assert_eq!(place.folders.read(first, 0, 10).unwrap(), b"");
        let far = (1 << 40) - 3;
        place.folders.write(first, far, b"end").unwrap();
        place.folders.write(first, 2, b"start").unwrap();
        assert_eq!(place.folders.read(first, 0, 9).unwrap(), b"\0\0start\0\0");
        assert_eq!(place.folders.read(first, far, 100).unwrap(), b"end");
        for (start, content) in [(far, "ends"), (u64::MAX, "a")] {
            let result = place.folders.write(first, start, content.as_bytes());
            assert_eq!(reason(result), "The plugin wrote outside of a file");
        }
        assert_eq!(
            reason(place.folders.write(second, 0, b"a")),
            "The plugin wrote outside of a file"
        );
        assert_eq!(place.all(), ["one/", "one/a/", "one/a/b.bin.part"]);
        place.folders.sync(new.id).unwrap();
        for _ in 0..2 {
            assert_eq!(place.folders.finish(first).unwrap(), place.path("one").join("a/b.bin"));
            place.folders.finish(second).unwrap();
        }
        assert_eq!(place.all(), ["one/", "one/a/", "one/a/b.bin", "one/empty"]);
        // The file can still be read and corrected.
        place.folders.write(first, 0, b"no").unwrap();
        assert_eq!(place.folders.read(first, 0, 4).unwrap(), b"nost");
        place.folders.sync(new.id).unwrap();
        place.restart();
        let again = place.open("one", &files, true).unwrap();
        assert_eq!(again.files, [(Some(1 << 40), true), (Some(0), true)]);
        place.folders.delete(again.id).unwrap();
        assert_eq!(place.all(), [""; 0]);
        assert!(place.open("one", &files, true).is_err(), "the folder is gone");
    }

    #[test]
    fn a_new_folder_does_not_use_another_one() {
        let mut place = Place::new();
        fs::create_dir(place.path("one")).unwrap();
        fs::write(place.path("one/a"), "from the user").unwrap();
        let files = [file(&["a"], 9)];
        assert!(place.open("one", &files, true).is_err());
        let new = place.open("one", &files, false).unwrap();
        assert_eq!(new.name, "one (2)");
        place.folders.write((new.id, 0), 0, b"content").unwrap();
        assert_eq!(fs::read(place.path("one/a")).unwrap(), b"from the user");

        // A single file is directly in the downloads folder.
        let single = [file(&[], 9)];
        fs::write(place.path("plan.pdf"), "from the user").unwrap();
        fs::write(place.path("plan (2).pdf.part"), "from the user").unwrap();
        let names = [(); 2].map(|()| place.open("../plan.pdf", &single, false).unwrap());
        assert_eq!([&names[0].name, &names[1].name], ["plan (3).pdf", "plan (4).pdf"]);
        let slot = (names[0].id, 0);
        place.folders.write(slot, 0, b"content").unwrap();
        assert_eq!(place.folders.finish(slot).unwrap(), place.path("plan (3).pdf"));
        place.folders.delete(slot.0).unwrap();
        // A file that the user adds under the name of a single file stays.
        let other = (names[1].id, 0);
        fs::write(place.path("plan (4).pdf.part"), "from the user").unwrap();
        let strange = "plan (4).pdf.part in the downloads folder does not belong to the plugin";
        assert_eq!(reason(place.folders.write(other, 0, b"content")), strange);
        place.folders.delete(other.0).unwrap();
        let all = [
            "one (2)/",
            "one (2)/a.part",
            "one/",
            "one/a",
            "plan (2).pdf.part",
            "plan (4).pdf.part",
            "plan.pdf",
        ];
        assert_eq!(place.all(), all);
    }

    #[test]
    fn a_file_of_the_user_is_not_overwritten_or_deleted() {
        let mut place = Place::new();
        let files = [file(&["a", "b"], 9), file(&["c", "d"], 9), file(&["e"], 9)];
        let new = place.open("one", &files, false).unwrap();
        for index in 0..2 {
            place.folders.write((new.id, index), 0, b"content").unwrap();
        }
        fs::write(place.path("one/a/b"), "from the user").unwrap();
        fs::create_dir(place.path("one/e.part")).unwrap();
        for result in [
            place.folders.finish((new.id, 0)).map(drop),
            place.folders.write((new.id, 2), 0, b"content"),
        ] {
            assert!(reason(result).ends_with("does not belong to the plugin"));
        }
        place.folders.delete(new.id).unwrap();
        assert_eq!(place.all(), ["one/", "one/a/", "one/a/b", "one/e.part/"]);
        assert_eq!(fs::read(place.path("one/a/b")).unwrap(), b"from the user");
    }

    #[test]
    fn a_file_that_the_user_adds_can_be_used_but_not_deleted() {
        let mut place = Place::new();
        let files = [file(&["a"], 9), file(&["b"], 9)];
        let new = place.open("one", &files, false).unwrap();
        fs::write(place.path("one/a"), "content").unwrap();
        assert_eq!(place.folders.read((new.id, 0), 0, 9).unwrap(), b"content");
        place.folders.close(new.id);
        let again = place.open("one", &files, true).unwrap();
        assert_eq!(again.files, [(Some(7), true), (None, false)]);
        place.folders.delete(again.id).unwrap();
        assert_eq!(place.all(), ["one/", "one/a"]);
    }

    #[cfg(unix)]
    #[test]
    fn a_link_does_not_lead_out_of_the_folder() {
        use std::os::unix::fs::symlink;

        let mut place = Place::new();
        let secret = place.folder.path().join("secret");
        fs::create_dir(&secret).unwrap();
        fs::write(secret.join("b"), "secret").unwrap();
        let files = [file(&["a", "b"], 9), file(&["c"], 9), file(&["d", "b"], 9)];
        let new = place.open("one", &files, false).unwrap();
        for index in [0, 2] {
            place.folders.write((new.id, index), 0, b"content").unwrap();
            place.folders.finish((new.id, index)).unwrap();
        }
        place.folders.close(new.id);
        // Another program replaces a folder and a file with links.
        fs::remove_dir_all(place.path("one/a")).unwrap();
        symlink(&secret, place.path("one/a")).unwrap();
        symlink(secret.join("b"), place.path("one/c.part")).unwrap();
        let again = place.open("one", &files, true).unwrap();
        assert_eq!(again.files, [(None, false), (None, false), (Some(7), true)]);
        for index in [0, 1] {
            let slot = (again.id, index);
            assert!(place.folders.read(slot, 0, 9).is_err());
            assert!(place.folders.write(slot, 0, b"content").is_err());
            assert!(place.folders.finish(slot).is_err());
        }
        assert!(place.folders.delete(again.id).is_err());
        assert_eq!(fs::read(secret.join("b")).unwrap(), b"secret");

        // The folder itself is a link.
        let last = place.open("two", &files, false).unwrap();
        fs::remove_dir(place.path("two")).unwrap();
        symlink(&secret, place.path("two")).unwrap();
        assert!(place.folders.write((last.id, 1), 0, b"content").is_err());
        assert_eq!(fs::read_dir(&secret).unwrap().count(), 1);
    }

    #[test]
    fn the_disk_does_not_get_full() {
        let mut place = Place::new();
        let files = [file(&["a"], 1 << 40)];
        let new = place.open("one", &files, false).unwrap();
        place.folders.space = |_| Ok(RESERVE + 10);
        assert_eq!(place.open("two", &files, false).unwrap().free, 10);
        place.folders.write((new.id, 0), 0, &[1; 10]).unwrap();
        let full = "The disk is almost full, so the last 500 MB stay free";
        assert_eq!(reason(place.folders.write((new.id, 0), 0, &[1; 11])), full);
        place.folders.space = |_| Ok(RESERVE - 1);
        assert_eq!(reason(place.open("three", &files, false)), full);
        assert_eq!(place.folders.read((new.id, 0), 0, 20).unwrap(), [1; 10]);
        // A known folder still opens, and it continues when there is space again.
        place.folders.close(new.id);
        let again = place.open("one", &files, true).unwrap();
        assert_eq!((again.free, again.files[0]), (0, (Some(10), false)));
        place.folders.space = |_| Ok(u64::MAX);
        place.folders.write((again.id, 0), 10, &[2; 11]).unwrap();
    }

    #[test]
    fn a_crash_leaves_a_folder_that_opens_again() {
        let mut place = Place::new();
        let files = [file(&["a"], 9), file(&["b"], 9)];
        let new = place.open("one", &files, false).unwrap();
        for index in 0..2 {
            place.folders.write((new.id, index), 0, b"content").unwrap();
        }
        place.folders.sync(new.id).unwrap();
        // The end of the last write is missing, and a reserved name is left over.
        place.restart();
        OpenOptions::new().write(true).open(place.path("one/a.part")).unwrap().set_len(3).unwrap();
        fs::write(place.path("one/b"), "").unwrap();
        let record = place.folder.path().join("records/one");
        let mut record = OpenOptions::new().append(true).open(record).unwrap();
        record.write_all(b"+b\n+c").unwrap();
        let again = place.open("one", &files, true).unwrap();
        assert_eq!(again.files, [(Some(3), false), (Some(7), false)]);
        for index in 0..2 {
            place.folders.write((again.id, index), 0, b"content").unwrap();
            place.folders.finish((again.id, index)).unwrap();
        }
        assert_eq!(place.all(), ["one/", "one/a", "one/b"]);
        place.folders.delete(again.id).unwrap();
        assert_eq!(place.all(), [""; 0]);
    }

    #[test]
    fn only_a_few_files_are_open_in_the_system() {
        let mut place = Place::new();
        let names: Vec<_> = (0..MOST_HANDLES * 3).map(|number| number.to_string()).collect();
        let files: Vec<_> = names.iter().map(|name| file(&[name], 9)).collect();
        let new = place.open("one", &files, false).unwrap();
        for round in 0..2 {
            for index in 0..files.len() {
                place.folders.write((new.id, index), round, b"content").unwrap();
                assert!(place.folders.handles.len() <= MOST_HANDLES);
            }
        }
        place.folders.sync(new.id).unwrap();
        assert_eq!(place.folders.read((new.id, 5), 0, 9).unwrap(), b"ccontent");
        place.folders.close(new.id);
        assert!(place.folders.handles.is_empty());
    }
}
