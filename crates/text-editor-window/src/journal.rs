//! A folder on this computer with the undo steps of each file. It has every change within a moment,
//! so unsaved text survives a crash of the editor, of its host and of the computer.
//!
//! Each file of the journal belongs to one buffer. It starts with a magic number and with a byte that
//! is set if the buffer has unsaved text. After them comes a list of parts with their length and
//! their checksum. The first part has the text before all changes, and each further part has one
//! change. After a crash during a write, the last part can be incomplete, and is ignored.

use std::collections::HashMap;
use std::fs::{self, DirBuilder, File, TryLockError};
use std::io::{self, ErrorKind, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime};

use serde::{Deserialize, Serialize};
use text_editor_plugin::{hex, sha256};
use text_editor_protocol::{Answer, Reply};
use text_editor_text::{Document, Entries, Entry, Text};

use crate::last_session::{LastSession, SessionFile};
use crate::{News, path};

/// The start of each file. The last digit is the version of the format.
const MAGIC: &[u8] = b"journal1";
const SAVED: u8 = b'0';
const UNSAVED: u8 = b'1';
/// The length of the length and the checksum before each part.
const FRAME: usize = 8;

/// A file without unsaved text is deleted this long after its last change.
const KEPT_FOR: Duration = Duration::from_hours(30 * 24);
/// The file is written to the disk after this pause, or during longer work after `LONGEST`. Before
/// that, a crash of the computer can lose it, but a crash of the editor cannot.
const PAUSE: Duration = Duration::from_secs(1);
const LONGEST: Duration = Duration::from_secs(5);

/// If the undo steps of a file have more bytes than `MOST`, only the last ones with `FEWER` bytes
/// remain when it opens.
const MOST: usize = 8 << 20;
const FEWER: usize = MOST / 2;
/// The undo steps of a file with a larger journal end when it closes.
const LARGEST: u64 = 32 << 20;
/// The maximum number of windows with the same file, or with an own `*scratch*`.
const WINDOWS: usize = 50;

/// A buffer with a journal.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Owner {
    /// The path of the file.
    File(String),
    Scratch,
}

impl Owner {
    /// Returns the name of the buffer for a message.
    pub fn name(&self) -> &str {
        match self {
            Self::File(path) => path::name(path),
            Self::Scratch => "*scratch*",
        }
    }
}

/// A job for the thread of the journal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JournalJob {
    /// Stores the new undo steps of a buffer.
    Write { owner: Owner, entries: Entries, is_unsaved: bool },
    /// Ends the work with a buffer. Its undo steps stay for the next time if `is_kept` is set.
    Close { owner: Owner, is_kept: bool },
    /// Finds the unsaved text of windows that have ended.
    Look,
    /// Opens the text of an earlier `*scratch*`.
    OpenScratch,
    /// Stores the files and the panes of this window as the last session.
    StoreSession(LastSession),
    /// Requests the last session of an earlier window.
    ReadSession,
}

/// A message from the thread of the journal.
#[derive(Clone, Debug)]
pub enum JournalNews {
    /// The buffers of ended windows with unsaved text.
    Unsaved(Vec<Owner>),
    /// The document of a file. It comes directly before the response of the host that opens the file.
    Opened(String, Box<Document>),
    Scratch(Box<Document>),
    /// The last session, if there is one.
    Session(Option<LastSession>),
    /// The last undo steps of a buffer could not be stored. The next job has to send all of them.
    Failed(Owner, String),
}

enum Work {
    Job(JournalJob),
    Open(String, Sender<Document>),
    End,
}

/// The thread that writes the journal.
#[derive(Debug)]
pub struct Journal {
    work: Sender<Work>,
    thread: Option<JoinHandle<()>>,
}

/// Opens the journals of the files that the host opens.
#[derive(Clone, Debug)]
pub struct JournalReader {
    work: Sender<Work>,
}

impl Journal {
    /// Starts the thread, which first looks for unsaved text of windows that have ended.
    pub fn start(data: &Path, tell: impl FnMut(JournalNews) + Send + 'static) -> Self {
        let (work, waiting) = channel();
        let folder = data.join("journal");
        let session = SessionFile::new(data);
        let thread = thread::spawn(move || {
            Writer { folder, open: HashMap::new(), syncs: syncing(), session, tell }.run(&waiting);
        });
        Self { work, thread: Some(thread) }
    }

    pub fn send(&self, job: JournalJob) {
        let _ = self.work.send(Work::Job(job));
    }

    pub fn reader(&self) -> JournalReader {
        JournalReader { work: self.work.clone() }
    }

    /// Finishes all jobs and ends the thread.
    pub fn finish(&mut self) {
        let _ = self.work.send(Work::End);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for Journal {
    fn drop(&mut self) {
        self.finish();
    }
}

impl JournalReader {
    /// Returns the document of the journal for a file that the host has just opened. It waits for the
    /// jobs before it, so it can take a moment.
    pub fn before(&self, news: &News) -> Option<JournalNews> {
        let News::Reply(Reply { result: Ok(Answer::Opened { path, .. }), .. }) = news else {
            return None;
        };
        let (answer, answers) = channel();
        self.work.send(Work::Open(path.clone(), answer)).ok()?;
        Some(JournalNews::Opened(path.clone(), Box::new(answers.recv().ok()?)))
    }
}

/// Starts a thread that waits until files are on the disk. Meanwhile, the journal can continue.
fn syncing() -> Sender<File> {
    let (files, waiting) = channel::<File>();
    thread::spawn(move || {
        for file in waiting {
            let _ = file.sync_data();
        }
    });
    files
}

/// An open file of the journal. Its lock tells other windows that this one still runs.
#[derive(Debug)]
struct Own {
    path: PathBuf,
    file: File,
    is_unsaved: bool,
    /// Whether the file has changes that may not be on the disk yet.
    is_new: bool,
    /// Whether a write has failed. The next one replaces the whole file.
    is_broken: bool,
}

/// The content of a file of the journal.
struct Content {
    owner: Owner,
    document: Document,
    /// The number of bytes up to the end of the last complete part.
    length: usize,
    /// The number of bytes of the undo steps.
    steps: usize,
}

struct Writer<T> {
    folder: PathBuf,
    open: HashMap<Owner, Own>,
    syncs: Sender<File>,
    session: SessionFile,
    tell: T,
}

impl<T: FnMut(JournalNews)> Writer<T> {
    fn run(mut self, waiting: &Receiver<Work>) {
        self.look();
        let mut first = None;
        loop {
            let is_new = self.open.values().any(|own| own.is_new);
            let work = if is_new {
                let first = *first.get_or_insert_with(Instant::now);
                match waiting.recv_timeout(PAUSE.min(LONGEST.saturating_sub(first.elapsed()))) {
                    Ok(work) => work,
                    Err(RecvTimeoutError::Timeout) => {
                        self.sync();
                        continue;
                    }
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            } else {
                first = None;
                let Ok(work) = waiting.recv() else { break };
                work
            };
            match work {
                Work::End => break,
                Work::Open(path, answer) => {
                    if let Some(document) = self.open(&Owner::File(path)) {
                        let _ = answer.send(document);
                    }
                }
                Work::Job(job) => self.perform(job),
            }
        }
        // The thread for this ends together with the program.
        for own in self.open.values().filter(|own| own.is_new) {
            let _ = own.file.sync_data();
        }
    }

    fn sync(&mut self) {
        for own in self.open.values_mut().filter(|own| own.is_new) {
            own.is_new = false;
            if let Ok(file) = own.file.try_clone() {
                let _ = self.syncs.send(file);
            }
        }
    }

    fn perform(&mut self, job: JournalJob) {
        match job {
            JournalJob::Write { owner, entries, is_unsaved } => {
                if let Err(error) = self.write(&owner, &entries, is_unsaved) {
                    if let Some(own) = self.open.get_mut(&owner) {
                        own.is_broken = true;
                    }
                    (self.tell)(JournalNews::Failed(owner, error.to_string()));
                }
            }
            JournalJob::Close { owner, is_kept } => self.close(&owner, is_kept),
            JournalJob::Look => self.look(),
            JournalJob::OpenScratch => {
                if let Some(document) = self.open(&Owner::Scratch) {
                    (self.tell)(JournalNews::Scratch(Box::new(document)));
                }
            }
            JournalJob::StoreSession(session) => {
                // An error loses no text. The writes of the journal to the same folder report theirs.
                let _ = self.session.store(&session);
            }
            JournalJob::ReadSession => (self.tell)(JournalNews::Session(self.session.earlier())),
        }
    }

    fn write(&mut self, owner: &Owner, entries: &Entries, is_unsaved: bool) -> io::Result<()> {
        let entries = match entries {
            Entries::Whole(text, entries) => return self.begin(owner, text, entries, is_unsaved),
            Entries::More(entries) => entries,
        };
        // After a failed write, the window sends all steps again.
        let Some(own) = self.open.get_mut(owner).filter(|own| !own.is_broken) else {
            return Ok(());
        };
        let mut parts = Vec::new();
        for entry in entries {
            add_part(&mut parts, entry)?;
        }
        // Before the first unsaved change, so that a crash between both does not hide it.
        if is_unsaved && !own.is_unsaved {
            own.set_unsaved(true)?;
        }
        own.file.write_all(&parts)?;
        if !is_unsaved && own.is_unsaved {
            own.set_unsaved(false)?;
        }
        own.is_new = true;
        Ok(())
    }

    /// Starts the journal of a buffer, in place of an earlier one.
    fn begin(
        &mut self,
        owner: &Owner,
        text: &Text,
        entries: &[Entry],
        is_unsaved: bool,
    ) -> io::Result<()> {
        make_folder(&self.folder)?;
        let new = tempfile::Builder::new().prefix(".new-").make_in(&self.folder, create)?;
        let (mut file, new_path) = new.into_parts();
        let mut content = MAGIC.to_vec();
        content.push(if is_unsaved { UNSAVED } else { SAVED });
        add_part(&mut content, &(owner, text.to_string()))?;
        for entry in entries {
            add_part(&mut content, entry)?;
        }
        file.write_all(&content)?;
        file.try_lock()?;
        let path = match self.open.get(owner) {
            Some(own) => own.path.clone(),
            None => self.free_path(owner)?,
        };
        // On Windows, this also replaces a file that the thread for syncs still has.
        fs::rename(&new_path, &path)?;
        let own = Own { path, file, is_unsaved, is_new: true, is_broken: false };
        self.open.insert(owner.clone(), own);
        Ok(())
    }

    /// Returns a path for a new file, in place of an old one without unsaved text. Other windows can
    /// have the files of the same buffer.
    fn free_path(&self, owner: &Owner) -> io::Result<PathBuf> {
        let is_free = |path: &PathBuf| match Own::open(path.clone()) {
            Ok(Some(own)) => !own.is_unsaved,
            Ok(None) => false,
            Err(error) => error.kind() == ErrorKind::NotFound,
        };
        self.paths(owner).find(is_free).ok_or_else(|| ErrorKind::AlreadyExists.into())
    }

    /// Returns the possible paths for a buffer. The name of a file does not show its path.
    fn paths(&self, owner: &Owner) -> impl Iterator<Item = PathBuf> {
        let name = match owner {
            Owner::File(path) => hex(&sha256(path.as_bytes())[..16]),
            Owner::Scratch => "scratch".to_owned(),
        };
        (0..WINDOWS).map(move |number| self.folder.join(format!("{name}-{number}.journal")))
    }

    /// Returns the document of an ended window. One with unsaved text comes first, and otherwise the
    /// newest one. Further changes of the buffer go to the same file.
    fn open(&mut self, owner: &Owner) -> Option<Document> {
        if self.open.contains_key(owner) {
            return None;
        }
        let mut found: Vec<_> =
            self.paths(owner).filter_map(|path| Own::open(path).ok()?).collect();
        found.sort_by_key(|own| (own.is_unsaved, own.changed()));
        while let Some(mut own) = found.pop() {
            let Some(content) = own.read().filter(|content| content.owner == *owner) else {
                continue;
            };
            let mut document = content.document;
            if own.continue_after(content.length).is_err() {
                continue;
            }
            let is_unsaved = own.is_unsaved;
            self.open.insert(owner.clone(), own);
            if content.steps > MOST {
                document.forget_old_steps(FEWER);
                if let Some(entries) = document.take_entries() {
                    self.write(owner, &entries, is_unsaved).ok()?;
                }
            }
            return Some(document);
        }
        None
    }

    fn close(&mut self, owner: &Owner, is_kept: bool) {
        let Some(own) = self.open.remove(owner) else { return };
        // The thread that syncs can still have the file, but the buffer can open again now.
        let _ = own.file.unlock();
        let is_large = own.file.metadata().is_ok_and(|file| file.len() > LARGEST);
        if !is_kept || is_large && !own.is_unsaved {
            drop(own.file);
            let _ = fs::remove_file(own.path);
        } else if own.is_new {
            let _ = self.syncs.send(own.file);
        }
    }

    /// Reports the unsaved text of windows that have ended, and deletes old files.
    fn look(&mut self) {
        let mut unsaved = Vec::new();
        for file in fs::read_dir(&self.folder).into_iter().flatten().flatten() {
            let path = file.path();
            let is_old = file.metadata().and_then(|file| file.modified()).is_ok_and(is_old);
            // A lock on every file would hide some of them from another window that starts now.
            if !is_old && !File::open(&path).is_ok_and(|mut file| is_unsaved(&mut file)) {
                continue;
            }
            let Ok(Some(mut own)) = Own::open(path) else { continue };
            let content = if own.is_unsaved { own.read() } else { None };
            match content {
                Some(Content { owner, document, .. }) if has_unsaved_text(&owner, &document) => {
                    unsaved.push((own.changed(), owner));
                }
                _ if is_old => {
                    let _ = fs::remove_file(own.path);
                }
                _ => {}
            }
        }
        unsaved.sort_by_key(|(changed, _)| *changed);
        let mut owners: Vec<_> = unsaved.into_iter().map(|(_, owner)| owner).collect();
        owners.dedup();
        (self.tell)(JournalNews::Unsaved(owners));
    }
}

impl Own {
    /// Opens and locks a file. Returns `None` if another window has it.
    fn open(path: PathBuf) -> io::Result<Option<Self>> {
        let mut file = File::options().read(true).write(true).open(&path)?;
        match file.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Ok(None),
            Err(TryLockError::Error(error)) => return Err(error),
        }
        let is_unsaved = is_unsaved(&mut file);
        Ok(Some(Self { path, file, is_unsaved, is_new: false, is_broken: false }))
    }

    /// Returns the time of the last change.
    fn changed(&self) -> SystemTime {
        let changed = self.file.metadata().and_then(|file| file.modified());
        changed.unwrap_or_else(|_| SystemTime::now())
    }

    fn read(&mut self) -> Option<Content> {
        let mut bytes = Vec::new();
        self.file.seek(SeekFrom::Start(0)).ok()?;
        self.file.read_to_end(&mut bytes).ok()?;
        Content::read(&bytes)
    }

    /// Removes an incomplete part, so that the next one starts at `length`.
    fn continue_after(&mut self, length: usize) -> io::Result<()> {
        let length = length as u64;
        if self.file.metadata()?.len() != length {
            self.file.set_len(length)?;
        }
        self.file.seek(SeekFrom::Start(length))?;
        Ok(())
    }

    fn set_unsaved(&mut self, is_unsaved: bool) -> io::Result<()> {
        self.file.seek(SeekFrom::Start(MAGIC.len() as u64))?;
        self.file.write_all(&[if is_unsaved { UNSAVED } else { SAVED }])?;
        self.file.seek(SeekFrom::End(0))?;
        self.is_unsaved = is_unsaved;
        Ok(())
    }
}

impl Content {
    fn read(bytes: &[u8]) -> Option<Self> {
        let rest = bytes.strip_prefix(MAGIC)?.get(1..)?;
        let (first, mut rest) = next_part(rest)?;
        let (owner, text): (Owner, String) = postcard::from_bytes(first).ok()?;
        let mut document = Document::new(Text::from(text.as_str()));
        let start = bytes.len() - rest.len();
        while let Some((part, after)) = next_part(rest) {
            let Ok(entry) = postcard::from_bytes::<Entry>(part) else { break };
            if document.repeat(entry).is_err() {
                break;
            }
            rest = after;
        }
        let length = bytes.len() - rest.len();
        Some(Self { owner, document, length, steps: length - start })
    }
}

/// Whether the text differs from the saved one. `*scratch*` never has a saved one.
fn has_unsaved_text(owner: &Owner, document: &Document) -> bool {
    let text = document.text();
    match owner {
        Owner::Scratch => !text.to_string().trim().is_empty(),
        Owner::File(_) => {
            !document.is_saved()
                && document.saved().is_none_or(|step| document.text_of(step) != *text)
        }
    }
}

fn is_old(changed: SystemTime) -> bool {
    changed.elapsed().is_ok_and(|age| age > KEPT_FOR)
}

/// Whether the head of a file says that the buffer has unsaved text.
fn is_unsaved(file: &mut File) -> bool {
    let mut head = [0; MAGIC.len() + 1];
    file.read_exact(&mut head).is_ok() && head.starts_with(MAGIC) && head.ends_with(&[UNSAVED])
}

fn add_part(content: &mut Vec<u8>, part: &impl Serialize) -> io::Result<()> {
    let part = postcard::to_stdvec(part).map_err(io::Error::other)?;
    let length = u32::try_from(part.len()).map_err(io::Error::other)?;
    content.extend(length.to_le_bytes());
    content.extend(checksum(&part));
    content.extend(part);
    Ok(())
}

/// Returns the first part and the bytes after it, or `None` if it is incomplete.
fn next_part(bytes: &[u8]) -> Option<(&[u8], &[u8])> {
    let (frame, rest) = bytes.split_at_checked(FRAME)?;
    let (length, sum) = frame.split_first_chunk::<4>()?;
    let length = usize::try_from(u32::from_le_bytes(*length)).ok()?;
    let (part, rest) = rest.split_at_checked(length)?;
    (checksum(part) == sum).then_some((part, rest))
}

fn checksum(part: &[u8]) -> [u8; 4] {
    let [first, second, third, fourth, ..] = sha256(part);
    [first, second, third, fourth]
}

/// Creates a file that only the user can read.
fn create(path: &Path) -> io::Result<File> {
    let mut options = File::options();
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.read(true).write(true).create_new(true).open(path)
}

/// Creates the folder. Only the user can read it, because it has the text of all edited files.
fn make_folder(folder: &Path) -> io::Result<()> {
    let mut builder = DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.recursive(true).create(folder)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn writer(folder: &Path) -> (Writer<impl FnMut(JournalNews)>, Receiver<JournalNews>) {
        let (sender, news) = channel();
        let tell = move |news| drop(sender.send(news));
        let (folder, session) = (folder.to_owned(), SessionFile::new(folder));
        (Writer { folder, open: HashMap::new(), syncs: syncing(), session, tell }, news)
    }

    fn write(document: &mut Document, owner: &Owner) -> JournalJob {
        let entries = document.take_entries().unwrap();
        JournalJob::Write { owner: owner.clone(), entries, is_unsaved: !document.is_saved() }
    }

    /// The disk is full for a moment. After that, only one file has the text.
    #[test]
    fn a_failed_write_is_replaced_by_the_next_one() {
        let folder = tempfile::tempdir().unwrap();
        let (mut writer, news) = writer(folder.path());
        let owner = Owner::File("/a.rs".into());
        let mut document = Document::new(Text::from("one\n"));
        document.insert("two ");
        writer.perform(write(&mut document, &owner));
        let own = writer.open.get_mut(&owner).unwrap();
        own.file = File::open(&own.path).unwrap();
        document.insert("three ");
        writer.perform(write(&mut document, &owner));
        assert!(matches!(news.recv().unwrap(), JournalNews::Failed(failed, _) if failed == owner));
        // This was on its way before the window heard of it.
        document.insert("four ");
        writer.perform(write(&mut document, &owner));
        document.stop_entries();
        document.insert("five ");
        writer.perform(write(&mut document, &owner));
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 1);
        drop(writer);
        assert!(news.try_recv().is_err());
        let (mut writer, _news) = self::writer(folder.path());
        let mut document = writer.open(&owner).unwrap();
        assert_eq!(document.text().to_string(), "two three four five one\n");
        document.go_to(0);
        assert_eq!(document.text().to_string(), "one\n");
    }

    #[test]
    fn old_steps_of_a_large_journal_are_forgotten() {
        let folder = tempfile::tempdir().unwrap();
        let (mut writer, _news) = writer(folder.path());
        let owner = Owner::File("/a.rs".into());
        let mut document = Document::new(Text::from(""));
        let line = "x".repeat(MOST / 10);
        for _ in 0..12 {
            document.insert(&line);
            document.seal_step();
        }
        let step = document.seal_step();
        document.set_saved(Some(step));
        writer.perform(write(&mut document, &owner));
        writer.close(&owner, true);
        let length = || {
            let file = fs::read_dir(folder.path()).unwrap().next().unwrap().unwrap();
            file.metadata().unwrap().len()
        };
        let before = length();
        let mut document = writer.open(&owner).unwrap();
        assert_eq!(document.text().len(), 12 * line.len());
        assert!(document.is_saved());
        // The first text has the forgotten steps now.
        assert!(length() <= before);
        document.go_to(0);
        assert_eq!(document.text().len(), 8 * line.len());
    }
}
