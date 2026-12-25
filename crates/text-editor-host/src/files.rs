use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::io::{self, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use text_editor_protocol::{Answer, Event, FileId, LONGEST_FRAME, Problem};
use text_editor_text::{Change, Text};

type Result = std::result::Result<Answer, Problem>;

/// The maximum number of symbolic links that `new_path` follows, which is also the limit of Linux.
const MOST_LINKS: usize = 40;

/// The maximum size of a file in bytes. The file and its path must fit into one message to the
/// window.
const LONGEST: u64 = LONGEST_FRAME as u64 - 64 * 1024;

/// The size and the modification time of a file, to detect changes by other programs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Stamp {
    length: u64,
    modified: Option<SystemTime>,
}

#[derive(Debug)]
struct File {
    path: PathBuf,
    text: Text,
    /// The content that was last read from the disk or written to it.
    on_disk: Text,
    windows_line_ends: bool,
    stamp: Option<Stamp>,
}

/// The open files of one window.
#[derive(Debug, Default)]
pub struct Files {
    open: BTreeMap<FileId, File>,
    next: u32,
}

impl Files {
    pub fn open(&mut self, path: &str) -> Result {
        let path = from_home(path);
        let (path, stamp, bytes) = match dunce::canonicalize(&path) {
            Ok(path) => {
                let stamp = stamp(&path).map_err(system)?;
                let bytes = content(&path)?;
                (path, stamp, bytes)
            }
            Err(error) if error.kind() == ErrorKind::NotFound => {
                (new_path(&path).map_err(system)?, None, Vec::new())
            }
            Err(error) => return Err(system(error)),
        };
        let (text, windows_line_ends) = decode(bytes)?;
        let file = FileId(self.next);
        self.next += 1;
        let shown = path.to_string_lossy().into_owned();
        let on_disk = Text::from(text.as_str());
        let state = File { path, text: on_disk.clone(), on_disk, windows_line_ends, stamp };
        self.open.insert(file, state);
        Ok(Answer::Opened { file, path: shown, text })
    }

    /// Reopens a file at its new path after a move, with the content that was last read or written.
    /// If the disk has another version, the next save reports it, as it would without the move.
    pub fn reopen(&mut self, old: FileId, path: &str) -> Result {
        let path = Path::new(path);
        let path = dunce::canonicalize(path).unwrap_or_else(|_| path.to_owned());
        let old = self.file(old)?;
        let (on_disk, windows_line_ends) = (old.on_disk.clone(), old.windows_line_ends);
        let now = stamp(&path).map_err(system)?;
        // A move to another disk can round the modification time, so this also compares the
        // content.
        let is_same =
            now.is_none() || now == old.stamp || read(&path).is_ok_and(|now| now == on_disk);
        let stamp = if is_same { now } else { old.stamp };
        let file = FileId(self.next);
        self.next += 1;
        let (shown, text) = (path.to_string_lossy().into_owned(), on_disk.to_string());
        let state = File { path, text: on_disk.clone(), on_disk, windows_line_ends, stamp };
        self.open.insert(file, state);
        Ok(Answer::Opened { file, path: shown, text })
    }

    pub fn edit(&mut self, file: FileId, change: &Change) -> Result {
        change.apply(&mut self.file(file)?.text).map_err(|_| Problem::BadChange)?;
        Ok(Answer::Done)
    }

    pub fn save(&mut self, file: FileId, overwrite: bool) -> Result {
        let file = self.file(file)?;
        if !overwrite && stamp(&file.path).map_err(system)? != file.stamp {
            return Err(Problem::ChangedOnDisk);
        }
        // The save replaces the file by a rename, which would also overwrite a read-only file.
        if is_read_only(&file.path) {
            return Err(Problem::System("This file is read-only, so it was not saved".into()));
        }
        let text = file.text.to_string();
        let text = if file.windows_line_ends { text.replace('\n', "\r\n") } else { text };
        write_whole(&file.path, text.as_bytes()).map_err(system)?;
        file.on_disk = file.text.clone();
        file.stamp = stamp(&file.path).map_err(system)?;
        Ok(Answer::Done)
    }

    pub fn close(&mut self, file: FileId) -> Result {
        self.open.remove(&file).map(|_| Answer::Done).ok_or(Problem::UnknownFile)
    }

    pub fn path(&self, file: FileId) -> std::result::Result<PathBuf, Problem> {
        self.open.get(&file).map(|file| file.path.clone()).ok_or(Problem::UnknownFile)
    }

    /// Returns the line endings and the current read-only state of a file as an event.
    pub fn kept(&self, id: FileId) -> Option<Event> {
        let File { path, windows_line_ends, .. } = self.open.get(&id)?;
        Some(Event::Kept {
            file: id,
            has_windows_line_ends: *windows_line_ends,
            is_read_only: is_read_only(path),
        })
    }

    pub fn all(&self) -> impl Iterator<Item = FileId> {
        self.open.keys().copied()
    }

    pub fn text(&self, file: FileId) -> Option<Text> {
        self.open.get(&file).map(|file| file.text.clone())
    }

    fn file(&mut self, file: FileId) -> std::result::Result<&mut File, Problem> {
        self.open.get_mut(&file).ok_or(Problem::UnknownFile)
    }
}

/// Replaces a `~` at the start of a path with the home folder, as a shell does.
pub fn from_home(path: &str) -> PathBuf {
    let rest = Path::new(path).strip_prefix("~").ok();
    rest.zip(env::home_dir()).map_or_else(|| path.into(), |(rest, home)| home.join(rest))
}

/// Returns the path that a missing file will have when it is created. It resolves a broken symbolic
/// link to the file, and the links in the path of its folder.
fn new_path(path: &Path) -> io::Result<PathBuf> {
    let mut path = std::path::absolute(path)?;
    for _ in 0..MOST_LINKS {
        let Ok(target) = fs::read_link(&path) else { break };
        path = path.parent().map_or_else(|| target.clone(), |folder| folder.join(&target));
    }
    let folder = path.parent().and_then(|folder| dunce::canonicalize(folder).ok());
    Ok(match (folder, path.file_name()) {
        (Some(folder), Some(name)) => folder.join(name),
        _ => path,
    })
}

/// Whether the file exists and the host is not allowed to write to it. Programs that watch the file
/// do not see this check as a write.
fn is_read_only(path: &Path) -> bool {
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

/// Returns the text of a file on the disk, decoded as in `Files::open`.
pub fn read(path: &Path) -> std::result::Result<Text, Problem> {
    let (text, _) = decode(content(path)?)?;
    Ok(Text::from(text.as_str()))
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

fn stamp(path: &Path) -> io::Result<Option<Stamp>> {
    match fs::metadata(path) {
        Ok(data) => Ok(Some(Stamp { length: data.len(), modified: data.modified().ok() })),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Writes a temporary file in the same folder and renames it to `path`, so that a crash leaves
/// either the old or the new content.
pub fn write_whole(path: &Path, bytes: &[u8]) -> io::Result<()> {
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
    new.persist(path).map_err(|error| error.error)?;
    Ok(())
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
