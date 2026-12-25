use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::io::{self, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use text_editor_protocol::{Answer, Event, FileId, LONGEST_FRAME, Problem};
use text_editor_text::{Change, Text};

type Result = std::result::Result<Answer, Problem>;

/// How many links in a row lead to a new file, as on Linux.
const MOST_LINKS: usize = 40;

/// The most bytes of a file. It has to fit into one message to the window, together with its path.
const LONGEST: u64 = LONGEST_FRAME as u64 - 64 * 1024;

/// What tells one state of a file on disk from the next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Stamp {
    length: u64,
    modified: Option<SystemTime>,
}

#[derive(Debug)]
struct File {
    path: PathBuf,
    text: Text,
    /// The text that was last read or written.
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

    /// Opens a file again after a move. Only its path is new. When the disk has another text than
    /// the one that was last read or written, the next save finds that out, as without the move.
    pub fn reopen(&mut self, old: FileId, path: &str) -> Result {
        let path = Path::new(path);
        let path = dunce::canonicalize(path).unwrap_or_else(|_| path.to_owned());
        let old = self.file(old)?;
        let (on_disk, windows_line_ends) = (old.on_disk.clone(), old.windows_line_ends);
        let now = stamp(&path).map_err(system)?;
        // A move to another disk can round the time.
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
        // A new file would take the place of one that nobody may write into.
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

    /// How a file is on the disk now.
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

/// Puts the home folder in the place of a `~` that starts a path, as a shell does.
pub fn from_home(path: &str) -> PathBuf {
    let rest = Path::new(path).strip_prefix("~").ok();
    rest.zip(env::home_dir()).map_or_else(|| path.into(), |(rest, home)| home.join(rest))
}

/// The path that a file has once it is there. A link can lead to it, or to its folder.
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

/// Whether a file is there and this program may not write into it. Other programs do not see the
/// question as a write.
fn is_read_only(path: &Path) -> bool {
    #[cfg(unix)]
    let asked = rustix::fs::access(path, rustix::fs::Access::WRITE_OK).map_err(io::Error::from);
    // Only Windows itself can tell all rights. It reports no write when nothing was written.
    #[cfg(not(unix))]
    let asked = fs::OpenOptions::new().write(true).open(path);
    asked.is_err_and(|error| {
        matches!(error.kind(), ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem)
    })
}

/// The text of a file on the disk, as the window gets it when it opens the file.
pub fn read(path: &Path) -> std::result::Result<Text, Problem> {
    let (text, _) = decode(content(path)?)?;
    Ok(Text::from(text.as_str()))
}

fn content(path: &Path) -> std::result::Result<Vec<u8>, Problem> {
    let kind = fs::metadata(path).map_err(system)?.file_type();
    // A pipe can wait for its other end for ever, and a device can go on without an end.
    if !kind.is_file() && !kind.is_dir() {
        return Err(Problem::System("This is a pipe or a device, and not a file".into()));
    }
    let mut bytes = Vec::new();
    let file = fs::File::open(path).map_err(system)?;
    file.take(LONGEST + 1).read_to_end(&mut bytes).map_err(system)?;
    if bytes.len() as u64 > LONGEST {
        return Err(Problem::System("The file is too large for the editor".into()));
    }
    Ok(bytes)
}

/// The first part of a text file, which is all of it when it is not long.
pub fn start(path: &Path) -> std::result::Result<String, Problem> {
    const MOST: u64 = 256 * 1024;
    // A read of something else can wait forever.
    if !fs::metadata(path).map_err(system)?.is_file() {
        return Err(Problem::NotText);
    }
    let mut bytes = Vec::new();
    let mut file = fs::File::open(path).map_err(system)?.take(MOST);
    file.read_to_end(&mut bytes).map_err(system)?;
    if let Err(error) = std::str::from_utf8(&bytes)
        && error.error_len().is_none()
        && file.limit() == 0
    {
        bytes.truncate(error.valid_up_to());
    }
    decode(bytes).map(|(text, _)| text)
}

/// Turns the bytes of a file into its text, and tells whether its lines ended like on Windows.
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

/// Writes a new file beside the old one and puts it in its place, so a crash leaves one of the two.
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
        // The group comes first, because a new group can take rights away.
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

/// Gives a new file the further rights and the notes of the old one, as far as the system lets it.
#[cfg(target_os = "linux")]
fn copy_attributes(old: &Path, new: &fs::File) {
    use rustix::fs::{XattrFlags, fsetxattr, getxattr, listxattr};
    // Linux allows no longer list and no longer value.
    let (mut names, mut value) = (vec![0; 64 * 1024], vec![0; 64 * 1024]);
    let length = listxattr(old, &mut names[..]).unwrap_or_default();
    for name in names[..length].split(|byte| *byte == 0).filter(|name| !name.is_empty()) {
        if let Ok(length) = getxattr(old, name, &mut value[..]) {
            let _ = fsetxattr(new, name, &value[..length], XattrFlags::empty());
        }
    }
}

#[expect(clippy::needless_pass_by_value, reason = "it is the function of a map_err")]
pub fn system(error: io::Error) -> Problem {
    Problem::System(error.to_string())
}
