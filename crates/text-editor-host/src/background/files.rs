//! The files that one plugin can use: those that the user has selected for it, its new files and
//! folders in the downloads folder, and those in its own folder.

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use text_editor_interface::{
    Call, FileId, FolderId, LARGEST_FILE, LARGEST_PART, Opened, OpenedFolder, Outcome, PlannedFile,
    Problem, StoredFile,
};

use super::folders::{Folders, Slot};
use super::services::wrong;
use crate::files::from_home;
use crate::writing::write_whole;

/// The maximum length of a file name in bytes. File systems allow 255.
const LONGEST_NAME: usize = 200;
/// The number of names that a new file tries, such as `plan (2).pdf`.
pub const MOST_NAMES: u32 = 10_000;
/// The maximum number of files in the folder of a plugin, and their maximum size together in bytes.
const MOST_FILES: usize = 1024;
const MOST_STORED: u64 = 256 * 1024 * 1024;
/// The maximum length of the name of such a file.
const LONGEST_OWN_NAME: usize = 64;
/// The folder with the records about the downloads. No file of the plugin can have this name.
const RECORDS: &str = ".downloads";

#[derive(Debug)]
enum Own {
    Selected(File),
    New(Partial),
    Stored(Slot),
}

#[derive(Debug)]
pub struct PluginFiles {
    /// The folder of the plugin.
    folder: PathBuf,
    /// The sizes of the files in the folder, after the first change to it.
    stored: Option<BTreeMap<String, u64>>,
    folders: Folders,
    open: BTreeMap<FileId, Own>,
    last: u32,
}

impl PluginFiles {
    pub fn new(folder: PathBuf) -> Self {
        let folders = Folders::new(folder.join(RECORDS));
        Self { folder, stored: None, folders, open: BTreeMap::new(), last: 0 }
    }

    fn add(&mut self, file: Own) -> FileId {
        self.last += 1;
        self.open.insert(FileId(self.last), file);
        FileId(self.last)
    }

    /// Opens a file that the user has selected. The path can start with `~` for the home folder. A
    /// folder or a device is an error.
    pub fn select(&mut self, path: &str) -> Result<Opened, String> {
        let path = from_home(path);
        let explain = |error: io::Error| match error.kind() {
            ErrorKind::NotFound => "The file does not exist".to_owned(),
            _ => format!("The file cannot be read: {error}"),
        };
        let data = fs::metadata(&path).map_err(explain)?;
        if data.is_dir() {
            return Err("This is a folder".into());
        }
        if !data.is_file() {
            return Err("This is not a file".into());
        }
        let file = self.add(Own::Selected(File::open(&path).map_err(explain)?));
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        Ok(Opened { file, name, size: data.len() })
    }

    pub fn answer(&mut self, call: Call) -> Result<Outcome, Problem> {
        let result = match call {
            Call::Create { name } => Partial::new(&downloads(), &safe_name(&name))
                .map(|file| Outcome::Created { file: self.add(Own::New(file)) }),
            Call::Read { file, start, length } => match self.open.get_mut(&file) {
                Some(Own::Selected(file)) => read(file, start, length).map(Outcome::Content),
                Some(Own::Stored(slot)) => {
                    self.folders.read(*slot, start, length).map(Outcome::Content)
                }
                _ => return wrong(),
            },
            Call::Append { file, content } => match self.open.get_mut(&file) {
                Some(Own::New(file)) => file.write(&content).map(|()| Outcome::Done),
                _ => return wrong(),
            },
            Call::Finish { file, is_complete } => self.finish(file, is_complete)?,
            Call::Load { name } => self.load(&name).map(Outcome::Loaded),
            Call::Save { name, content } => self.save(&name, &content).map(|()| Outcome::Done),
            Call::Delete { name } => self.delete(&name).map(|()| Outcome::Done),
            Call::OpenFolder { name, files, is_known } => {
                self.open_folder(&downloads(), &name, &files, is_known).map(Outcome::Folder)
            }
            Call::Write { file, start, content } => match self.open.get(&file) {
                Some(Own::Stored(slot)) => {
                    self.folders.write(*slot, start, &content).map(|()| Outcome::Done)
                }
                _ => return wrong(),
            },
            Call::Sync { folder }
            | Call::CloseFolder { folder }
            | Call::DeleteFolder { folder }
                if !self.folders.has(folder) =>
            {
                return wrong();
            }
            Call::Sync { folder } => self.folders.sync(folder).map(|()| Outcome::Done),
            Call::CloseFolder { folder } => {
                self.forget(folder);
                self.folders.close(folder);
                Ok(Outcome::Done)
            }
            Call::DeleteFolder { folder } => {
                self.forget(folder);
                self.folders.delete(folder).map(|()| Outcome::Done)
            }
            _ => return wrong(),
        };
        result.map_err(|error| Problem::Failed(explain(&error)))
    }

    fn finish(&mut self, file: FileId, is_complete: bool) -> Result<io::Result<Outcome>, Problem> {
        let path = match self.open.get(&file) {
            Some(Own::Stored(slot)) if is_complete => self.folders.finish(*slot),
            Some(Own::Stored(_)) | None => return Err(Problem::NotAllowed),
            Some(_) => match self.open.remove(&file) {
                Some(Own::New(file)) if is_complete => file.finish(),
                _ => return Ok(Ok(Outcome::Done)),
            },
        };
        Ok(path.map(|path| Outcome::Finished { path: path.to_string_lossy().into_owned() }))
    }

    /// Removes the files of a folder.
    fn forget(&mut self, folder: FolderId) {
        self.open.retain(|_, file| !matches!(file, Own::Stored(slot) if slot.0 == folder));
    }

    fn open_folder(
        &mut self,
        downloads: &Path,
        name: &str,
        files: &[PlannedFile],
        is_known: bool,
    ) -> io::Result<OpenedFolder> {
        let new = self.folders.open(downloads, name, files, is_known)?;
        let files = new.files.into_iter().enumerate().map(|(index, (size, is_complete))| {
            let file = self.add(Own::Stored((new.id, index)));
            StoredFile { file, size, is_complete }
        });
        let files = files.collect();
        Ok(OpenedFolder { folder: new.id, name: new.name, files, free: new.free })
    }

    /// Reads a file from the folder of the plugin.
    fn load(&self, name: &str) -> io::Result<Option<Vec<u8>>> {
        let file = match File::open(self.own(name)?) {
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            file => file?,
        };
        let mut content = Vec::new();
        file.take(LARGEST_FILE as u64 + 1).read_to_end(&mut content)?;
        if content.len() > LARGEST_FILE { Err(too_large(name)) } else { Ok(Some(content)) }
    }

    /// Replaces a file in the folder of the plugin, or creates it.
    fn save(&mut self, name: &str, content: &[u8]) -> io::Result<()> {
        let path = self.own(name)?;
        if content.len() > LARGEST_FILE {
            return Err(too_large(name));
        }
        create_private(&self.folder)?;
        let stored = self.stored()?;
        if !stored.contains_key(name) && stored.len() >= MOST_FILES {
            return Err(io::Error::other("The plugin has too many files"));
        }
        let others = stored.iter().filter(|(other, _)| *other != name).map(|(_, size)| size);
        if others.sum::<u64>() + content.len() as u64 > MOST_STORED {
            let most = MOST_STORED / (1024 * 1024);
            return Err(io::Error::other(format!("The plugin can store only {most} MB")));
        }
        write_whole(&path, content)?;
        self.stored()?.insert(name.to_owned(), content.len() as u64);
        Ok(())
    }

    /// Deletes a file in the folder of the plugin.
    fn delete(&mut self, name: &str) -> io::Result<()> {
        match fs::remove_file(self.own(name)?) {
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            result => result?,
        }
        if let Some(stored) = &mut self.stored {
            stored.remove(name);
        }
        Ok(())
    }

    /// Returns the sizes of the files in the folder of the plugin. Only the first call reads it.
    fn stored(&mut self) -> io::Result<&mut BTreeMap<String, u64>> {
        if self.stored.is_none() {
            let mut stored = BTreeMap::new();
            for entry in fs::read_dir(&self.folder)? {
                let entry = entry?;
                if entry.file_type()?.is_file() {
                    let name = entry.file_name().to_string_lossy().into_owned();
                    stored.insert(name, entry.metadata()?.len());
                }
            }
            self.stored = Some(stored);
        }
        self.stored.as_mut().ok_or_else(|| ErrorKind::NotFound.into())
    }

    /// Returns the path of a file in the folder of the plugin. Two names never mean the same file, also
    /// not on Windows, and no name leads out of the folder.
    fn own(&self, name: &str) -> io::Result<PathBuf> {
        let is_letter = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit();
        let is_plain = name.len() <= LONGEST_OWN_NAME
            && name.bytes().all(|byte| is_letter(byte) || b".-_".contains(&byte))
            && name.bytes().next().is_some_and(is_letter)
            && !name.ends_with('.')
            && !is_reserved(name);
        if is_plain {
            Ok(self.folder.join(name))
        } else {
            Err(io::Error::other("The plugin used a wrong file name"))
        }
    }
}

/// Returns the reason for the user.
fn explain(error: &io::Error) -> String {
    match error.kind() {
        ErrorKind::StorageFull | ErrorKind::QuotaExceeded => "The disk is full".into(),
        _ => error.to_string(),
    }
}

fn too_large(name: &str) -> io::Error {
    io::Error::other(format!("{name} is too large"))
}

/// Creates a folder that other users of the computer cannot read.
pub fn create_private(folder: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.recursive(true).create(folder)
}

/// Reads a part of a file, which is shorter only at its end.
pub fn read(file: &mut File, start: u64, length: u32) -> io::Result<Vec<u8>> {
    file.seek(SeekFrom::Start(start))?;
    let mut content = Vec::new();
    file.take(u64::from(length).min(LARGEST_PART as u64)).read_to_end(&mut content)?;
    Ok(content)
}

/// Returns the folder for downloads of the user. Tests set `TEXT_EDITOR_DOWNLOADS`.
pub fn downloads() -> PathBuf {
    let set = std::env::var_os("TEXT_EDITOR_DOWNLOADS").map(PathBuf::from);
    let folder = || folder_of_user().or_else(|| Some(std::env::home_dir()?.join("Downloads")));
    set.or_else(folder).unwrap_or_else(std::env::temp_dir)
}

#[cfg(windows)]
fn folder_of_user() -> Option<PathBuf> {
    let paths = windows::Storage::UserDataPaths::GetDefault().ok()?;
    let folder = paths.Downloads().ok()?.to_string();
    (!folder.is_empty()).then(|| folder.into())
}

/// Reads the setting of the desktop, which has the name of the folder in the language of the user.
#[cfg(not(windows))]
fn folder_of_user() -> Option<PathBuf> {
    let home = std::env::home_dir()?;
    let settings = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from);
    let settings = settings.filter(|folder| folder.is_absolute());
    let settings = settings.unwrap_or_else(|| home.join(".config")).join("user-dirs.dirs");
    folder_in(&fs::read_to_string(settings).ok()?, &home)
}

#[cfg(not(windows))]
fn folder_in(settings: &str, home: &Path) -> Option<PathBuf> {
    let value = settings.lines().find_map(|line| line.trim().strip_prefix("XDG_DOWNLOAD_DIR="))?;
    let value = value.trim().trim_matches('"');
    let folder = match value.strip_prefix("$HOME") {
        Some(rest) => home.join(rest.trim_start_matches('/')),
        None => PathBuf::from(value),
    };
    folder.is_absolute().then_some(folder)
}

/// Whether a character can change how a name looks, or is not allowed in a name on Windows.
pub fn is_unsafe(character: char) -> bool {
    let changes_direction = matches!(character,
        '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
    character.is_control() || changes_direction || r#"<>:"|?*"#.contains(character)
}

/// Whether Windows reserves a name, with any extension.
fn is_reserved(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or_default().trim_end().to_ascii_uppercase();
    let numbered = ["COM", "LPT"].iter().find_map(|device| stem.strip_prefix(device));
    let has_number = numbered.is_some_and(|number| {
        let mut digits = number.chars();
        matches!((digits.next(), digits.next()), (Some('0'..='9' | '¹' | '²' | '³'), None))
    });
    has_number || ["CON", "PRN", "AUX", "NUL"].contains(&stem.as_str())
}

/// Splits a name before its extension.
pub fn split(name: &str) -> (&str, &str) {
    let end = name.rfind('.').filter(|end| *end > 0 && name.len() - end <= 20);
    name.split_at(end.unwrap_or(name.len()))
}

/// Returns a safe name for a new file. Another person can have chosen it, so it loses its folders and
/// all characters that are not allowed.
pub fn safe_name(name: &str) -> String {
    let last = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let clean: String = last.chars().map(|one| if is_unsafe(one) { '_' } else { one }).collect();
    let clean = clean.trim_start().trim_end_matches(|end: char| end == '.' || end.is_whitespace());
    let clean = if clean.is_empty() { "File" } else { clean };
    let (stem, extension) = split(clean);
    let stem = &stem[..stem.floor_char_boundary(LONGEST_NAME - extension.len())];
    let mark = if is_reserved(clean) { "_" } else { "" };
    format!("{mark}{stem}{extension}")
}

/// Creates a file with the name, or with a number after it if there is a file with this name.
fn create(folder: &Path, name: &str) -> io::Result<(PathBuf, File)> {
    let (stem, extension) = split(name);
    let names = (2..MOST_NAMES).map(|number| format!("{stem} ({number}){extension}"));
    for name in std::iter::once(name.to_owned()).chain(names) {
        let path = folder.join(name);
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            result => return result.map(|file| (path, file)),
        }
    }
    Err(ErrorKind::AlreadyExists.into())
}

/// A new file. It has another name until it is complete, and it is deleted if the
/// plugin stops before that.
#[derive(Debug)]
pub struct Partial {
    folder: PathBuf,
    name: String,
    path: PathBuf,
    file: Option<File>,
}

impl Partial {
    pub fn new(folder: &Path, name: &str) -> io::Result<Self> {
        fs::create_dir_all(folder)?;
        let (path, file) = create(folder, &format!("{name}.part"))?;
        Ok(Self { folder: folder.to_owned(), name: name.to_owned(), path, file: Some(file) })
    }

    pub fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.file.as_mut().map_or(Ok(()), |file| file.write_all(bytes))
    }

    /// Renames the file to its final name. No other file is overwritten.
    pub fn finish(mut self) -> io::Result<PathBuf> {
        if let Some(file) = self.file.take() {
            file.sync_all()?;
        }
        mark(&self.path);
        // The new file reserves the name.
        let (path, reserved) = create(&self.folder, &self.name)?;
        drop(reserved);
        fs::rename(&self.path, &path).inspect_err(|_| drop(fs::remove_file(&path)))?;
        self.path.clear();
        Ok(path)
    }
}

impl Drop for Partial {
    fn drop(&mut self) {
        self.file = None;
        if !self.path.as_os_str().is_empty() {
            let _ = fs::remove_file(&self.path);
        }
    }
}

/// Records that a file is from the internet, so that Windows warns before it starts a program. A
/// file system without this record ignores it.
pub fn mark(path: &Path) {
    if cfg!(windows) {
        let mut stream = path.as_os_str().to_owned();
        stream.push(":Zone.Identifier");
        let _ = fs::write(stream, "[ZoneTransfer]\r\nZoneId=3\r\n");
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn a_name_is_safe_for_all_systems() {
        for (given, wanted) in [
            ("plan.pdf", "plan.pdf"),
            ("../../.bashrc", ".bashrc"),
            (r"C:\Windows\system.ini", "system.ini"),
            ("a/b\\", "File"),
            ("..", "File"),
            ("", "File"),
            ("gpj.\u{202e}exe", "gpj._exe"),
            ("a\nb:c?.txt", "a_b_c_.txt"),
            ("name. . ", "name"),
            ("con.txt", "_con.txt"),
            ("LPT1", "_LPT1"),
            ("COM10.txt", "COM10.txt"),
            ("\u{dc}bung.tar.gz", "\u{dc}bung.tar.gz"),
        ] {
            assert_eq!(safe_name(given), wanted, "{given:?}");
        }
        let long = safe_name(&format!("{}.pdf", "\u{e9}".repeat(300)));
        assert_eq!((long.len(), long.ends_with("\u{e9}.pdf")), (LONGEST_NAME, true));
    }

    proptest! {
        #[test]
        fn a_name_stays_in_its_folder(given in any::<String>()) {
            let name = safe_name(&given);
            prop_assert!(!name.contains(['/', '\\', '\0']) && !name.is_empty());
            let path = Path::new("a").join(&name);
            prop_assert_eq!(path.parent(), Some(Path::new("a")));
            prop_assert!(name.len() <= LONGEST_NAME + 1);
        }
    }

    #[test]
    fn a_download_does_not_overwrite_a_file() {
        let parent = tempfile::tempdir().unwrap();
        let folder = parent.path().join("Downloads");
        let save = |content: &str| {
            let mut file = Partial::new(&folder, "plan.pdf").unwrap();
            file.write(content.as_bytes()).unwrap();
            file.finish().unwrap()
        };
        assert_eq!(save("one"), folder.join("plan.pdf"));
        assert_eq!(save("two"), folder.join("plan (2).pdf"));
        assert_eq!(fs::read_to_string(folder.join("plan.pdf")).unwrap(), "one");
        assert_eq!(fs::read_to_string(folder.join("plan (2).pdf")).unwrap(), "two");
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 2);
    }

    #[test]
    fn an_incomplete_download_is_deleted() {
        let folder = tempfile::tempdir().unwrap();
        let mut file = Partial::new(folder.path(), "plan.pdf").unwrap();
        file.write(b"one").unwrap();
        assert!(folder.path().join("plan.pdf.part").exists());
        drop(file);
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 0);
    }

    #[test]
    fn a_plugin_reads_only_the_selected_file() {
        let folder = tempfile::tempdir().unwrap();
        let path = |name: &str| folder.path().join(name).to_str().unwrap().to_owned();
        fs::write(path("plan.pdf"), "one two").unwrap();
        let mut files = PluginFiles::new(folder.path().join("own"));
        assert_eq!(files.select(&path("missing")).unwrap_err(), "The file does not exist");
        assert_eq!(files.select(&path("")).unwrap_err(), "This is a folder");
        let Opened { file, name, size } = files.select(&path("plan.pdf")).unwrap();
        assert_eq!((name.as_str(), size), ("plan.pdf", 7));
        let mut read = |start, length| files.answer(Call::Read { file, start, length });
        assert_eq!(read(0, 3).unwrap(), Outcome::Content(b"one".to_vec()));
        assert_eq!(read(4, u32::MAX).unwrap(), Outcome::Content(b"two".to_vec()));
        assert_eq!(read(7, 3).unwrap(), Outcome::Content(Vec::new()));
        let content = b"no".to_vec();
        assert_eq!(files.answer(Call::Append { file, content }), Err(Problem::NotAllowed));
        let finish = Call::Finish { file, is_complete: false };
        assert_eq!(files.answer(finish.clone()), Ok(Outcome::Done));
        assert_eq!(files.answer(finish), Err(Problem::NotAllowed));
        assert_eq!(fs::read_to_string(path("plan.pdf")).unwrap(), "one two");
    }

    #[test]
    fn a_plugin_has_files_only_in_its_folder() {
        let folder = tempfile::tempdir().unwrap();
        let mut files = PluginFiles::new(folder.path().join("plugin-data/one"));
        let mut load = |name: &str| files.answer(Call::Load { name: name.into() });
        assert_eq!(load("a.toml"), Ok(Outcome::Loaded(None)));
        fs::write(folder.path().join("secret"), "no").unwrap();
        let long = "a".repeat(LONGEST_OWN_NAME + 1);
        let wrong =
            ["", ".", "..", "../../secret", "a/b", "a\\b", "A", "a:b", ".a", "a.", "é", "a b"];
        for name in wrong.into_iter().chain(["nul", "com1.toml", long.as_str()]) {
            assert!(matches!(load(name), Err(Problem::Failed(_))), "{name}");
        }
        let mut save =
            |name: &str, content: Vec<u8>| files.answer(Call::Save { name: name.into(), content });
        for content in [vec![1; LARGEST_FILE], b"two".to_vec()] {
            assert_eq!(save("a.toml", content), Ok(Outcome::Done));
        }
        assert!(save("a.toml", vec![1; LARGEST_FILE + 1]).is_err());
        assert!(save("../a", Vec::new()).is_err());
        for number in 1..MOST_FILES {
            assert_eq!(save(&number.to_string(), Vec::new()), Ok(Outcome::Done));
        }
        assert!(save("last", Vec::new()).is_err(), "there are too many");
        assert_eq!(save("1", b"new".to_vec()), Ok(Outcome::Done), "it replaces a file");
        let loaded = files.answer(Call::Load { name: "a.toml".into() });
        assert_eq!(loaded, Ok(Outcome::Loaded(Some(b"two".to_vec()))));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = files.folder.metadata().unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o700);
        }
    }

    #[test]
    fn all_files_of_a_plugin_have_a_maximum_size() {
        let folder = tempfile::tempdir().unwrap();
        let mut files = PluginFiles::new(folder.path().join("one"));
        fs::create_dir(&files.folder).unwrap();
        // The size counts, and not the space on the disk.
        let old = File::create(files.folder.join("old")).unwrap();
        old.set_len(MOST_STORED - 10).unwrap();
        let mut save = |name: &str, size| {
            files.answer(Call::Save { name: name.into(), content: vec![1; size] })
        };
        assert_eq!(save("a", 8), Ok(Outcome::Done));
        let full = Problem::Failed("The plugin can store only 256 MB".into());
        assert_eq!(save("b", 3), Err(full));
        assert_eq!(save("a", 10), Ok(Outcome::Done), "it replaces a file");
        for _ in 0..2 {
            assert_eq!(files.answer(Call::Delete { name: "old".into() }), Ok(Outcome::Done));
        }
        let content = vec![1; 3];
        assert_eq!(files.answer(Call::Save { name: "b".into(), content }), Ok(Outcome::Done));
        assert!(files.answer(Call::Delete { name: "../one/a".into() }).is_err());
        assert_eq!(fs::read_dir(&files.folder).unwrap().count(), 2);
    }

    #[cfg(not(windows))]
    #[test]
    fn the_desktop_names_the_folder_for_downloads() {
        let home = Path::new("/home/anna");
        let read = |settings| folder_in(settings, home);
        let settings =
            "# a comment\nXDG_DESKTOP_DIR=\"$HOME/Tisch\"\nXDG_DOWNLOAD_DIR=\"$HOME/Laden\"\n";
        assert_eq!(read(settings), Some("/home/anna/Laden".into()));
        assert_eq!(read("XDG_DOWNLOAD_DIR=\"/data/new\""), Some("/data/new".into()));
        assert_eq!(read("XDG_DOWNLOAD_DIR=\"$HOME/\""), Some(home.join("")));
        assert_eq!(read("XDG_DOWNLOAD_DIR=\"\""), None);
        assert_eq!(read(""), None);
    }
}
