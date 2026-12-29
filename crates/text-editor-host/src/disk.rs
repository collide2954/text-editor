//! The known versions of the open files on the disk, and the thread that watches the files.

use std::collections::BTreeMap;
use std::fs::{self, Metadata};
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use text_editor_protocol::{Event, FileId, LONGEST_FILE, Problem};
use text_editor_text::Text;

use crate::files::{is_read_only, read, system};
use crate::outlet::Outlet;
use crate::writing::{write_new, write_whole};

/// The pause between two checks of the open files. They only read the metadata, so they also work
/// on a network disk, which does not report the changes of other computers.
const PERIOD: Duration = Duration::from_millis(500);
/// The pause between the first sign of a change and the read of the file. In this time, the other
/// program can finish writing, or create a file again that it has deleted.
const SETTLE: Duration = Duration::from_millis(50);

/// The size and the times of a file, to detect changes by other programs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stamp {
    length: u64,
    modified: Option<SystemTime>,
    /// The time of the last change of the content or of the properties, in seconds and nanoseconds. No
    /// program can set it. Windows does not have it here.
    changed: Option<(i64, i64)>,
}

impl Stamp {
    /// Returns the stamp of a file, or `None` if the file does not exist.
    fn read(path: &Path) -> io::Result<Option<Self>> {
        match fs::metadata(path) {
            Ok(data) => Ok(Some(Self::of(&data))),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    pub fn of(data: &Metadata) -> Self {
        #[cfg(unix)]
        let changed = {
            use std::os::unix::fs::MetadataExt;
            Some((data.ctime(), data.ctime_nsec()))
        };
        #[cfg(not(unix))]
        let changed = None;
        Self { length: data.len(), modified: data.modified().ok(), changed }
    }

    /// Returns the stamp after a rename, which is a change of the properties.
    pub fn renamed(self, data: &Metadata) -> Self {
        Self { changed: Self::of(data).changed, ..self }
    }
}

/// The byte order mark that some programs write at the start of a text file.
pub const MARK: char = '\u{feff}';

/// The parts of a file on the disk that are not in its text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Form {
    pub has_windows_line_ends: bool,
    /// Whether the file starts with [`MARK`].
    pub has_mark: bool,
}

/// The decoded content of a text file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Content {
    pub text: Text,
    pub form: Form,
}

impl Content {
    /// Returns the bytes for the disk, unless no file can have so many.
    fn bytes(&self) -> Result<Vec<u8>, Problem> {
        let Form { has_windows_line_ends, has_mark } = self.form;
        let mut text = self.text.to_string();
        if has_windows_line_ends {
            text = text.replace('\n', "\r\n");
        }
        if has_mark {
            text.insert(0, MARK);
        }
        if text.len() > LONGEST_FILE as usize {
            return Err(Problem::System("The text is too large for a file".into()));
        }
        Ok(text.into_bytes())
    }
}

/// The content of a file with the stamp that it had before the read.
#[derive(Clone, Debug)]
pub struct Version {
    pub content: Content,
    stamp: Option<Stamp>,
}

impl Version {
    /// Reads a file. A missing file is empty and does not have a stamp.
    pub fn read(path: &Path) -> Result<Self, Problem> {
        // A write after this line changes the stamp, so the next check notices it.
        let stamp = Stamp::read(path).map_err(system)?;
        let content = stamp.map(|_| read(path)).transpose()?.unwrap_or_default();
        Ok(Self { content, stamp })
    }
}

/// An open file on the disk. A lock on it covers each check together with the read or the write that
/// follows, so that the watcher does not report a save of the editor.
#[derive(Debug)]
pub struct Disk {
    path: PathBuf,
    /// The version that was last read or written. The next save may overwrite it.
    known: Version,
    /// The stamp at the last check. It differs from the one of `known` after a change that the window
    /// has not loaded.
    seen: Option<Stamp>,
}

pub type Shared = Arc<Mutex<Disk>>;

pub fn lock(disk: &Mutex<Disk>) -> MutexGuard<'_, Disk> {
    disk.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Disk {
    pub const fn new(path: PathBuf, known: Version) -> Self {
        let seen = known.stamp;
        Self { path, known, seen }
    }

    /// Continues with the known content after a move of the file to `path`.
    pub fn moved(&self, path: PathBuf) -> Result<Self, Problem> {
        let now = Stamp::read(&path).map_err(system)?;
        let mut disk = Self::new(path, self.known.clone());
        // A move to another disk can round the modification time, so this also compares the content.
        if disk.has_known(now) {
            disk.set_stamp(now);
        }
        Ok(disk)
    }

    /// Creates a file, and the missing folders in its path.
    pub fn create(path: PathBuf, content: Content, overwrite: bool) -> Result<Self, Problem> {
        match fs::metadata(&path) {
            Ok(data) if !data.is_file() => {
                return Err(Problem::System("This is a pipe or a device, not a file".into()));
            }
            Ok(_) if !overwrite => return Err(Problem::Exists),
            _ => {}
        }
        check_writable(&path)?;
        make_folder(&path)?;
        let bytes = content.bytes()?;
        let stamp = if overwrite { write_whole(&path, &bytes) } else { write_new(&path, &bytes) };
        let stamp = stamp.map_err(|error| match error.kind() {
            ErrorKind::AlreadyExists => Problem::Exists,
            _ => system(error),
        })?;
        Ok(Self::new(path, Version { content, stamp: Some(stamp) }))
    }

    pub const fn content(&self) -> &Content {
        &self.known.content
    }

    /// Whether the file existed at the last read or write.
    pub const fn exists(&self) -> bool {
        self.known.stamp.is_some()
    }

    /// Whether the file with the stamp `now` still has the known content. This is also true for a
    /// deleted file, because a save cannot overwrite anything there.
    fn has_known(&self, now: Option<Stamp>) -> bool {
        now.is_none()
            || now == self.known.stamp
            || read(&self.path).is_ok_and(|content| content == self.known.content)
    }

    const fn set_stamp(&mut self, stamp: Option<Stamp>) {
        (self.known.stamp, self.seen) = (stamp, stamp);
    }

    /// Writes the document to the file. Without `overwrite`, this fails if the file has another version
    /// than the known one.
    pub fn save(&mut self, text: Text, overwrite: bool) -> Result<(), Problem> {
        let now = Stamp::read(&self.path).map_err(system)?;
        if !overwrite && !self.has_known(now) {
            self.seen = now;
            return Err(Problem::ChangedOnDisk);
        }
        check_writable(&self.path)?;
        make_folder(&self.path)?;
        let content = Content { text, ..self.known.content };
        let stamp = write_whole(&self.path, &content.bytes()?).map_err(system)?;
        self.known.content = content;
        self.set_stamp(Some(stamp));
        Ok(())
    }

    /// Reads the file for the window. The known version stays the old one until `accept`, because the
    /// window can refuse the new one.
    pub fn reload(&mut self) -> Result<Version, Problem> {
        let version = Version::read(&self.path)?;
        if version.stamp.is_none() {
            return Err(Problem::System("The file does not exist on the disk".into()));
        }
        self.seen = version.stamp;
        Ok(version)
    }

    /// Makes a version from `reload` the known one. If the file has changed again since then, the
    /// next check reports it.
    pub fn accept(&mut self, version: Version) {
        self.seen = version.stamp;
        self.known = version;
    }

    /// Returns whether the file is gone, if it has kept the new stamp `now` and has another content
    /// than the known one.
    fn news(&mut self, now: Option<Stamp>) -> Option<bool> {
        if now == self.seen || Stamp::read(&self.path).ok()? != now {
            return None;
        }
        self.seen = now;
        let is_gone = now.is_none();
        let is_known = self.has_known(now);
        if is_known {
            self.known.stamp = now;
        }
        (is_gone || !is_known).then_some(is_gone)
    }
}

fn check_writable(path: &Path) -> Result<(), Problem> {
    // A save replaces the file by a rename, which would also overwrite a read-only file.
    if is_read_only(path) {
        return Err(Problem::System("This file is read-only, so it was not saved".into()));
    }
    Ok(())
}

fn make_folder(path: &Path) -> Result<(), Problem> {
    path.parent().map_or(Ok(()), fs::create_dir_all).map_err(system)
}

enum Job {
    Open(FileId, Shared),
    Close(FileId),
    Look,
}

/// Checks the open files on a separate thread, and reports the changes of other programs. Dropping
/// this value stops the reports, even when the thread waits for a disk that does not respond.
pub struct Watcher {
    jobs: Sender<Job>,
    outlet: Outlet,
}

impl Watcher {
    pub fn start(tell: impl Fn(Event) + Send + Sync + 'static) -> Self {
        let outlet = Outlet::new(Arc::new(tell));
        let own = outlet.clone();
        let (jobs, waiting) = channel();
        thread::spawn(move || watch(&waiting, &|event| own.tell(event)));
        Self { jobs, outlet }
    }

    pub fn open(&self, file: FileId, disk: Shared) {
        let _ = self.jobs.send(Job::Open(file, disk));
    }

    pub fn close(&self, file: FileId) {
        let _ = self.jobs.send(Job::Close(file));
    }

    /// Requests a check at once.
    pub fn look(&self) {
        let _ = self.jobs.send(Job::Look);
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        self.outlet.close();
    }
}

fn watch(jobs: &Receiver<Job>, tell: &impl Fn(Event)) {
    let mut files = BTreeMap::new();
    let mut next = Instant::now();
    loop {
        let job = if files.is_empty() {
            jobs.recv().map_err(|_| RecvTimeoutError::Disconnected)
        } else {
            jobs.recv_timeout(next.saturating_duration_since(Instant::now()))
        };
        match job {
            Ok(Job::Open(file, disk)) => {
                files.insert(file, disk);
                continue;
            }
            Ok(Job::Close(file)) => {
                files.remove(&file);
                continue;
            }
            Ok(Job::Look) | Err(RecvTimeoutError::Timeout) => check(&files, tell),
            Err(RecvTimeoutError::Disconnected) => return,
        }
        next = Instant::now() + PERIOD;
    }
}

fn check(files: &BTreeMap<FileId, Shared>, tell: &impl Fn(Event)) {
    let new = files.iter().filter_map(|(file, shared)| {
        let disk = lock(shared);
        // If the disk does not respond, the next check tries again.
        let now = Stamp::read(&disk.path).ok()?;
        (now != disk.seen).then_some((*file, shared, now))
    });
    let changed: Vec<_> = new.collect();
    if changed.is_empty() {
        return;
    }
    thread::sleep(SETTLE);
    for (file, disk, now) in changed {
        let news = lock(disk).news(now);
        if let Some(is_gone) = news {
            tell(Event::DiskChanged { file, is_gone });
        }
    }
}
