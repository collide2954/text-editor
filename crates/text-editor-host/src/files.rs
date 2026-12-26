use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::io::{self, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use tempfile::{NamedTempFile, PersistError};
use text_editor_protocol::{Answer, Event, FileId, LONGEST_FRAME, Problem};
use text_editor_text::{Change, Text};

use crate::disk::{Content, Disk, Shared, Stamp, Version, lock};

type Result = std::result::Result<Answer, Problem>;

/// The maximum number of symbolic links that `new_path` follows, which is also the limit of Linux.
const MOST_LINKS: usize = 40;

/// The maximum size of a file in bytes. The file and its path must fit into one message to the
/// window.
const LONGEST: u64 = LONGEST_FRAME as u64 - 64 * 1024;

#[derive(Debug)]
struct File {
    path: PathBuf,
    text: Text,
    /// The file on the disk, which the watcher checks at the same time.
    disk: Shared,
    /// The version that `reload` has read, until the window sends the next edit.
    reloaded: Option<Version>,
    /// Whether an edit was refused, so that the text differs from the one in the window.
    is_out_of_sync: bool,
}

impl File {
    fn new(path: PathBuf, disk: Disk) -> Self {
        let (text, disk) = (disk.content().text.clone(), Arc::new(Mutex::new(disk)));
        Self { path, text, disk, reloaded: None, is_out_of_sync: false }
    }

    /// Accepts the version from `reload` if it is now the text of the document, and drops it
    /// otherwise. Returns whether it was accepted.
    fn finish_reload(&mut self) -> bool {
        let version = self.reloaded.take().filter(|version| version.content.text == self.text);
        let is_loaded = version.is_some();
        if let Some(version) = version {
            lock(&self.disk).accept(version);
        }
        is_loaded
    }
}

/// The open files of one window.
#[derive(Debug, Default)]
pub struct Files {
    open: BTreeMap<FileId, File>,
    next: u32,
}

impl Files {
    pub fn open(&mut self, path: &str) -> Result {
        let path = resolved(&from_home(path)).map_err(system)?;
        let version = Version::read(&path)?;
        Ok(self.add(path.clone(), Disk::new(path, version)))
    }

    /// Reopens a file at its new path after a move, with the content that was last read or written.
    /// If the disk has another version, the next save reports it, as it would without the move.
    pub fn reopen(&mut self, old: FileId, path: &str) -> Result {
        let path = Path::new(path);
        let path = dunce::canonicalize(path).unwrap_or_else(|_| path.to_owned());
        let disk = lock(&self.file(old)?.disk).moved(path.clone())?;
        Ok(self.add(path, disk))
    }

    fn add(&mut self, path: PathBuf, disk: Disk) -> Answer {
        let file = FileId(self.next);
        self.next += 1;
        let state = File::new(path, disk);
        let (path, text) = (state.path.to_string_lossy().into_owned(), state.text.to_string());
        self.open.insert(file, state);
        Answer::Opened { file, path, text }
    }

    /// Applies an edit. Returns whether it has loaded the version from `reload`.
    pub fn edit(&mut self, id: FileId, change: &Change) -> std::result::Result<bool, Problem> {
        let file = self.synced(id)?;
        if change.apply(&mut file.text).is_err() {
            file.is_out_of_sync = true;
            return Err(Problem::OutOfSync { file: id });
        }
        Ok(file.finish_reload())
    }

    /// Replaces the text of a file, after an edit was refused.
    pub fn replace(&mut self, id: FileId, text: &str) -> Result {
        let file = self.file(id)?;
        file.text = Text::from(text);
        file.is_out_of_sync = false;
        file.finish_reload();
        Ok(Answer::Done)
    }

    /// Reads a file from the disk again, and returns its content. The document stays the same until
    /// the window sends the difference as an edit.
    pub fn reload(&mut self, id: FileId) -> Result {
        let file = self.file(id)?;
        let version = lock(&file.disk).reload()?;
        let text = version.content.text.to_string();
        if version.content.text == file.text {
            lock(&file.disk).accept(version);
        } else {
            file.reloaded = Some(version);
        }
        Ok(Answer::Text(text))
    }

    pub fn save(&mut self, id: FileId, overwrite: bool) -> Result {
        let file = self.synced(id)?;
        lock(&file.disk).save(file.text.clone(), overwrite)?;
        file.reloaded = None;
        Ok(Answer::Done)
    }

    /// Writes a document to another path with the line endings of `old`, and opens it there.
    pub fn save_as(
        &mut self,
        old: Option<FileId>,
        path: &str,
        text: &str,
        overwrite: bool,
    ) -> Result {
        let is_folder = path.ends_with(std::path::is_separator);
        let path = resolved(&from_home(path)).map_err(system)?;
        if is_folder || path.is_dir() {
            return Err(Problem::System(format!("{} is a folder", path.display())));
        }
        if let Some((open, _)) = self.open.iter().find(|(_, file)| file.path == path) {
            if Some(*open) == old {
                return self.save(*open, overwrite);
            }
            let name = path.file_name().unwrap_or_default().display();
            return Err(Problem::System(format!("{name} is already open")));
        }
        let old = old.and_then(|old| self.open.get(&old));
        let has_windows_line_ends =
            old.is_some_and(|old| lock(&old.disk).content().has_windows_line_ends);
        let content = Content { text: Text::from(text), has_windows_line_ends };
        let disk = Disk::create(path.clone(), content, overwrite)?;
        Ok(self.add(path, disk))
    }

    pub fn close(&mut self, file: FileId) -> Result {
        self.open.remove(&file).map(|_| Answer::Done).ok_or(Problem::UnknownFile)
    }

    pub fn path(&self, file: FileId) -> std::result::Result<PathBuf, Problem> {
        self.open.get(&file).map(|file| file.path.clone()).ok_or(Problem::UnknownFile)
    }

    /// Returns the line endings and the current read-only state of a file as an event.
    pub fn kept(&self, id: FileId) -> Option<Event> {
        let File { path, disk, .. } = self.open.get(&id)?;
        Some(Event::Kept {
            file: id,
            has_windows_line_ends: lock(disk).content().has_windows_line_ends,
            is_read_only: is_read_only(path),
        })
    }

    /// Returns the event for a file that does not exist yet.
    pub fn new_file(&self, id: FileId) -> Option<Event> {
        let File { path, disk, .. } = self.open.get(&id)?;
        if lock(disk).exists() {
            return None;
        }
        let folder = path.parent().filter(|folder| !folder.exists());
        let folder = folder.map(|folder| folder.to_string_lossy().into_owned());
        Some(Event::New { file: id, folder })
    }

    pub fn all(&self) -> impl Iterator<Item = FileId> {
        self.open.keys().copied()
    }

    pub fn text(&self, file: FileId) -> Option<Text> {
        self.open.get(&file).map(|file| file.text.clone())
    }

    /// Returns the state of a file on the disk, for the watcher.
    pub fn disk(&self, file: FileId) -> Option<Shared> {
        self.open.get(&file).map(|file| Arc::clone(&file.disk))
    }

    fn file(&mut self, file: FileId) -> std::result::Result<&mut File, Problem> {
        self.open.get_mut(&file).ok_or(Problem::UnknownFile)
    }

    /// Returns a problem if an edit of the file was refused. The window answers it with `Replace`.
    pub fn check_sync(&self, id: FileId) -> std::result::Result<(), Problem> {
        let file = self.open.get(&id).ok_or(Problem::UnknownFile)?;
        if file.is_out_of_sync { Err(Problem::OutOfSync { file: id }) } else { Ok(()) }
    }

    fn synced(&mut self, id: FileId) -> std::result::Result<&mut File, Problem> {
        self.check_sync(id)?;
        self.file(id)
    }
}

/// Replaces a `~` at the start of a path with the home folder, as a shell does.
pub fn from_home(path: &str) -> PathBuf {
    let rest = Path::new(path).strip_prefix("~").ok();
    rest.zip(env::home_dir()).map_or_else(|| path.into(), |(rest, home)| home.join(rest))
}

/// Returns the canonical path of a file, which can be missing.
fn resolved(path: &Path) -> io::Result<PathBuf> {
    match dunce::canonicalize(path) {
        Err(error) if error.kind() == ErrorKind::NotFound => new_path(path),
        result => result,
    }
}

/// Returns the path that a missing file will have when it is created. It resolves a broken symbolic
/// link to the file, and the links in the path of the nearest folder that exists.
fn new_path(path: &Path) -> io::Result<PathBuf> {
    let mut path = std::path::absolute(path)?;
    for _ in 0..MOST_LINKS {
        let Ok(target) = fs::read_link(&path) else { break };
        path = path.parent().map_or_else(|| target.clone(), |folder| folder.join(&target));
    }
    let folder = path.ancestors().skip(1).find_map(|folder| {
        Some((path.strip_prefix(folder).ok()?, dunce::canonicalize(folder).ok()?))
    });
    Ok(folder.map(|(rest, folder)| folder.join(rest)).unwrap_or(path))
}

/// Whether the file exists and the host is not allowed to write to it. Programs that watch the file
/// do not see this check as a write.
pub fn is_read_only(path: &Path) -> bool {
    #[cfg(unix)]
    let asked = rustix::fs::access(path, rustix::fs::Access::WRITE_OK).map_err(io::Error::from);
    // On Windows, only an attempt to open the file covers all permissions. Windows does not report
    // a write when nothing was written.
    #[cfg(not(unix))]
    let asked = fs::OpenOptions::new().write(true).open(path);
    asked.is_err_and(|error| {
        matches!(error.kind(), ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem)
    })
}

/// Reads and decodes a text file.
pub fn read(path: &Path) -> std::result::Result<Content, Problem> {
    let (text, has_windows_line_ends) = decode(content(path)?)?;
    Ok(Content { text: Text::from(text.as_str()), has_windows_line_ends })
}

fn content(path: &Path) -> std::result::Result<Vec<u8>, Problem> {
    let kind = fs::metadata(path).map_err(system)?.file_type();
    // A read from a pipe can block forever, and a device can return endless data.
    if !kind.is_file() && !kind.is_dir() {
        return Err(Problem::System("This is a pipe or a device, not a file".into()));
    }
    let mut bytes = Vec::new();
    let file = fs::File::open(path).map_err(system)?;
    file.take(LONGEST + 1).read_to_end(&mut bytes).map_err(system)?;
    if bytes.len() as u64 > LONGEST {
        return Err(Problem::System("The file is too large for the editor".into()));
    }
    Ok(bytes)
}

/// Returns the start of a text file, up to 256 KiB.
pub fn start(path: &Path) -> std::result::Result<String, Problem> {
    const MOST: usize = 256 * 1024;
    // A read from a pipe or a device can block forever.
    if !fs::metadata(path).map_err(system)?.is_file() {
        return Err(Problem::NotText);
    }
    let mut bytes = Vec::new();
    let file = fs::File::open(path).map_err(system)?;
    file.take(MOST as u64 + 1).read_to_end(&mut bytes).map_err(system)?;
    if bytes.len() > MOST {
        // Without its `\n`, a `\r` at the end would count as a character of the text, and the other
        // line breaks would keep theirs.
        let is_in_line_break = bytes.ends_with(b"\r\n");
        bytes.truncate(MOST - usize::from(is_in_line_break));
        if let Err(error) = std::str::from_utf8(&bytes)
            && error.error_len().is_none()
        {
            bytes.truncate(error.valid_up_to());
        }
    }
    decode(bytes).map(|(text, _)| text)
}

/// Decodes the UTF-8 content of a file. If all line breaks are `\r\n`, it converts them to `\n` and
/// returns `true` with the text.
pub fn decode(bytes: Vec<u8>) -> std::result::Result<(String, bool), Problem> {
    let text = String::from_utf8(bytes).map_err(|_| Problem::NotText)?;
    let windows_line_ends = has_only_windows_line_ends(&text);
    let text = if windows_line_ends { text.replace("\r\n", "\n") } else { text };
    Ok((text, windows_line_ends))
}

fn has_only_windows_line_ends(text: &str) -> bool {
    let pairs = text.matches("\r\n").count();
    pairs > 0 && pairs == text.matches('\n').count() && pairs == text.matches('\r').count()
}

/// Writes a temporary file in the same folder and renames it to `path`, so that a crash leaves
/// either the old or the new content. Returns the stamp of the new file.
pub fn write_whole(path: &Path, bytes: &[u8]) -> io::Result<Stamp> {
    let new = write_beside(path, bytes)?;
    let stamp = Stamp::of(&new.as_file().metadata()?);
    new.persist(path).map_err(|error| error.error)?;
    Ok(stamp)
}

/// Writes a new file in the same way, and fails with `AlreadyExists` instead of replacing a file.
pub fn write_new(path: &Path, bytes: &[u8]) -> io::Result<Stamp> {
    let new = write_beside(path, bytes)?;
    let stamp = Stamp::of(&new.as_file().metadata()?);
    match new.persist_noclobber(path) {
        // Not every file system supports a rename that never replaces a file.
        Err(PersistError { error, file }) if error.kind() != ErrorKind::AlreadyExists => {
            if path.try_exists()? {
                return Err(ErrorKind::AlreadyExists.into());
            }
            file.persist(path).map_err(|error| error.error)?;
        }
        result => drop(result.map_err(|error| error.error)?),
    }
    Ok(stamp)
}

/// Writes a temporary file with the content, the permissions and the attributes that `path` gets.
fn write_beside(path: &Path, bytes: &[u8]) -> io::Result<NamedTempFile> {
    let folder = path.parent().ok_or(ErrorKind::InvalidInput)?;
    let mut new = tempfile::Builder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        new.permissions(fs::Permissions::from_mode(0o666));
    }
    let mut new = new.prefix(".text-editor-").tempfile_in(folder)?;
    new.write_all(bytes)?;
    if let Ok(old) = fs::metadata(path) {
        // A change of the group can clear permission bits, so the permissions are set after it.
        #[cfg(unix)]
        let _ = std::os::unix::fs::fchown(
            new.as_file(),
            None,
            Some(std::os::unix::fs::MetadataExt::gid(&old)),
        );
        new.as_file().set_permissions(old.permissions())?;
        #[cfg(target_os = "linux")]
        copy_attributes(path, new.as_file());
    }
    new.as_file().sync_all()?;
    Ok(new)
}

/// Copies the extended attributes of the old file, such as access control lists, as far as the
/// system allows it.
#[cfg(target_os = "linux")]
fn copy_attributes(old: &Path, new: &fs::File) {
    use rustix::fs::{XattrFlags, fsetxattr, getxattr, listxattr};
    // Linux limits the list of names and each value to 64 KiB.
    let (mut names, mut value) = (vec![0; 64 * 1024], vec![0; 64 * 1024]);
    let length = listxattr(old, &mut names[..]).unwrap_or_default();
    for name in names[..length].split(|byte| *byte == 0).filter(|name| !name.is_empty()) {
        if let Ok(length) = getxattr(old, name, &mut value[..]) {
            let _ = fsetxattr(new, name, &value[..length], XattrFlags::empty());
        }
    }
}

#[expect(clippy::needless_pass_by_value, reason = "`map_err` passes the error by value")]
pub fn system(error: io::Error) -> Problem {
    Problem::System(error.to_string())
}
