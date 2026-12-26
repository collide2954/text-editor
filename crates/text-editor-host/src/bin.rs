//! The recycle bin of the system.
//!
//! A file is only renamed on the same disk, into the recycle bin and back, so this module never
//! deletes a user's file.

use std::env;
use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::work::{Outcome, is_there, rename, said};

/// The recycle bin of the system, or a folder that replaces it in a test.
#[derive(Debug)]
pub struct Bin {
    folder: Option<PathBuf>,
}

/// A file or a folder in the recycle bin.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Kept {
    /// The original path.
    pub path: PathBuf,
    /// The path in the recycle bin.
    pub held: PathBuf,
    /// The metadata file of the recycle bin, with the original path and the deletion time.
    note: PathBuf,
}

impl Bin {
    pub fn of_system() -> Self {
        Self { folder: env::var_os("TEXT_EDITOR_BIN").map(PathBuf::from) }
    }

    #[cfg(test)]
    pub const fn at(folder: PathBuf) -> Self {
        Self { folder: Some(folder) }
    }

    /// Checks whether a file or a folder can go into the recycle bin, and returns the reason if
    /// not. It changes nothing.
    pub fn check(&self, path: &Path) -> Outcome<()> {
        self.place(path).map(drop)
    }

    pub fn put(&self, path: &Path) -> Outcome<Kept> {
        let place = self.place(path)?;
        let path = place.path.clone();
        place.prepare().map_err(|error| format!("Could not write to the recycle bin: {error}"))?;
        for number in 1.. {
            let (held, note) = place.names(number);
            let mut file = match fs::File::create_new(&note) {
                Ok(file) => file,
                Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(format!("Could not write to the recycle bin: {error}")),
            };
            let text = place.note();
            let written = file.write_all(&text).and_then(|()| rename(&path, &held));
            drop(file);
            let Err(error) = written else { return Ok(Kept { path, held, note }) };
            let _ = fs::remove_file(&note);
            if error.kind() != ErrorKind::AlreadyExists {
                return Err(said(&path, &error));
            }
        }
        Err("The recycle bin is full".into())
    }

    /// Moves a file or a folder back to its original path.
    pub fn restore(kept: &Kept) -> Outcome<()> {
        let name = kept.path.display();
        if !is_there(&kept.held) {
            return Err(format!("{name} is no longer in the recycle bin"));
        }
        if is_there(&kept.path) {
            return Err(format!("{name} already exists"));
        }
        rename(&kept.held, &kept.path).map_err(|error| said(&kept.path, &error))?;
        let _ = fs::remove_file(&kept.note);
        Ok(())
    }

    /// Finds the recycle bin for a path.
    fn place(&self, path: &Path) -> Outcome<Place> {
        let (Some(folder), Some(name)) = (path.parent(), path.file_name()) else {
            return Err(format!("{} cannot be deleted", path.display()));
        };
        let folder = dunce::canonicalize(folder).map_err(|error| said(folder, &error))?;
        let path = folder.join(name);
        let (bin, top) = match &self.folder {
            Some(bin) => (bin.clone(), None),
            None => find(&folder)?,
        };
        let bin = dunce::canonicalize(&bin).unwrap_or(bin);
        if path.starts_with(&bin) {
            return Err(format!("{} is already in the recycle bin", path.display()));
        }
        if bin.starts_with(&path) {
            return Err(format!("The recycle bin is inside {}", path.display()));
        }
        Ok(Place { bin, top, path })
    }
}

/// A path and the recycle bin for it.
struct Place {
    bin: PathBuf,
    /// The base folder of the paths in the metadata files, if they are relative.
    #[cfg_attr(not(unix), expect(dead_code, reason = "the paths are absolute on Windows"))]
    top: Option<PathBuf>,
    path: PathBuf,
}

/// Finds the recycle bin for a folder by the trash specification of freedesktop.org. It is in the
/// home folder, or for another disk in the top folder of that disk. The second path is that top
/// folder.
#[cfg(unix)]
fn find(folder: &Path) -> Outcome<(PathBuf, Option<PathBuf>)> {
    let data = env::var_os("XDG_DATA_HOME").map(PathBuf::from).filter(|path| path.is_absolute());
    let data = data.or_else(|| Some(env::home_dir()?.join(".local/share")));
    find_beside(data.map(|data| data.join("Trash")), folder)
}

#[cfg(unix)]
fn find_beside(home: Option<PathBuf>, folder: &Path) -> Outcome<(PathBuf, Option<PathBuf>)> {
    use std::os::unix::fs::MetadataExt;

    use rustix::fs::{Access, access};

    let disk = |path: &Path| fs::metadata(path).ok().map(|data| data.dev());
    let own = disk(folder);
    // A recycle bin that does not exist yet will be created in its nearest existing parent folder.
    let nearest = |path: &Path| path.ancestors().find(|path| path.exists()).map(PathBuf::from);
    let can_write = |path: &Path| {
        nearest(path).is_some_and(|path| access(path, Access::WRITE_OK | Access::EXEC_OK).is_ok())
    };
    if let Some(home) = home.filter(|home| nearest(home).and_then(|path| disk(&path)) == own) {
        return Ok((home, None));
    }
    let top = folder.ancestors().take_while(|path| disk(path) == own).last().unwrap_or(folder);
    let user = rustix::process::getuid().as_raw();
    let shared = top.join(".Trash");
    let is_shared =
        fs::symlink_metadata(&shared).is_ok_and(|data| data.is_dir() && data.mode() & 0o1000 != 0);
    let bin =
        if is_shared { shared.join(user.to_string()) } else { top.join(format!(".Trash-{user}")) };
    if !can_write(&bin) {
        return Err(format!("There is no recycle bin for {}", folder.display()));
    }
    Ok((bin, Some(top.into())))
}

#[cfg(unix)]
impl Place {
    fn prepare(&self) -> std::io::Result<()> {
        use std::os::unix::fs::DirBuilderExt;

        let mut folder = fs::DirBuilder::new();
        folder.recursive(true).mode(0o700);
        folder.create(self.bin.join("files"))?;
        folder.create(self.bin.join("info"))
    }

    /// Returns the path in the recycle bin and the path of the metadata file.
    fn names(&self, number: u32) -> (PathBuf, PathBuf) {
        let name = Path::new(self.path.file_name().unwrap_or_default());
        let end = name.extension().map(|end| format!(".{}", end.to_string_lossy()));
        // A file name has at most 255 bytes, so a long one is truncated to leave space for
        // `.trashinfo`.
        let end = end.filter(|end| end.len() < 40).unwrap_or_default();
        let start = name.to_string_lossy();
        let start = start.strip_suffix(&end).unwrap_or(&start);
        let length = (0..=180.min(start.len())).rev().find(|&at| start.is_char_boundary(at));
        let start = &start[..length.unwrap_or_default()];
        let number = if number == 1 { String::new() } else { format!(".{number}") };
        let name = format!("{start}{number}{end}");
        let note = self.bin.join("info").join(format!("{name}.trashinfo"));
        (self.bin.join("files").join(name), note)
    }

    fn note(&self) -> Vec<u8> {
        use std::fmt::Write;
        use std::os::unix::ffi::OsStrExt;

        let path = self.top.as_ref().and_then(|top| self.path.strip_prefix(top).ok());
        let mut text = String::from("[Trash Info]\nPath=");
        for &byte in path.unwrap_or(&self.path).as_os_str().as_bytes() {
            if byte.is_ascii_alphanumeric() || b"-._~/".contains(&byte) {
                text.push(byte.into());
            } else {
                let _ = write!(text, "%{byte:02X}");
            }
        }
        let now = now().strftime("%Y-%m-%dT%H:%M:%S");
        let _ = writeln!(text, "\nDeletionDate={now}");
        text.into_bytes()
    }
}

/// Returns the local time.
#[cfg(unix)]
fn now() -> jiff::civil::DateTime {
    jiff::tz::TimeZone::system().to_datetime(jiff::Timestamp::now())
}

/// Finds the recycle bin on the disk of a folder. Windows creates one on each internal disk, but
/// not on a network drive or a USB stick.
#[cfg(windows)]
fn find(folder: &Path) -> Outcome<(PathBuf, Option<PathBuf>)> {
    use std::path::{Component, Prefix};

    let none = || format!("There is no recycle bin for {}", folder.display());
    let Some(Component::Prefix(disk)) = folder.components().next() else { return Err(none()) };
    let (Prefix::Disk(letter) | Prefix::VerbatimDisk(letter)) = disk.kind() else {
        return Err(none());
    };
    let bins = PathBuf::from(format!("{}:\\$Recycle.Bin", char::from(letter)));
    let user = user().filter(|_| bins.is_dir()).ok_or_else(none)?;
    Ok((bins.join(user), None))
}

/// Returns the security identifier (SID) of the user, which is the name of their folder in the
/// recycle bin.
#[cfg(windows)]
fn user() -> Option<String> {
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

    let own = sysinfo::get_current_pid().ok()?;
    let mut system = System::new();
    let kind = ProcessRefreshKind::nothing().with_user(UpdateKind::Always);
    system.refresh_processes_specifics(ProcessesToUpdate::Some(&[own]), false, kind);
    Some(system.process(own)?.user_id()?.to_string())
}

#[cfg(windows)]
impl Place {
    fn prepare(&self) -> std::io::Result<()> {
        fs::create_dir_all(&self.bin)
    }

    /// Returns the path in the recycle bin and the path of the metadata file. The names differ only
    /// in their start, `$R` or `$I`.
    fn names(&self, number: u32) -> (PathBuf, PathBuf) {
        const LETTERS: &[u8; 36] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ";
        let now = std::time::UNIX_EPOCH.elapsed().unwrap_or_default().as_nanos();
        let mut rest = now / 100 + u128::from(number);
        let mut name = String::new();
        for _ in 0..6 {
            name.push(LETTERS[usize::try_from(rest % 36).unwrap_or_default()].into());
            rest /= 36;
        }
        let end = self.path.extension().map(std::ffi::OsStr::to_string_lossy);
        let end = end.map_or_default(|end| format!(".{end}"));
        (self.bin.join(format!("$R{name}{end}")), self.bin.join(format!("$I{name}{end}")))
    }

    /// Returns the metadata file in the format of Windows 10. It has the format version 2, the
    /// size, the deletion time in units of 100 nanoseconds since 1601, and the null-terminated path
    /// after its length.
    fn note(&self) -> Vec<u8> {
        use std::os::windows::ffi::OsStrExt;

        const TO_1970: u64 = 11_644_473_600;
        let now = std::time::UNIX_EPOCH.elapsed().unwrap_or_default();
        let time = (now.as_secs() + TO_1970) * 10_000_000 + u64::from(now.subsec_nanos()) / 100;
        let path: Vec<_> = self.path.as_os_str().encode_wide().chain([0]).collect();
        let length = u32::try_from(path.len()).unwrap_or_default();
        let mut note = Vec::new();
        for number in [2, size(&self.path), time] {
            note.extend(number.to_le_bytes());
        }
        note.extend(length.to_le_bytes());
        note.extend(path.into_iter().flat_map(u16::to_le_bytes));
        note
    }
}

/// Returns the size of a file in bytes, or the total size of all files in a folder.
#[cfg(windows)]
fn size(path: &Path) -> u64 {
    let Ok(data) = fs::symlink_metadata(path) else { return 0 };
    if !data.is_dir() {
        return data.len();
    }
    let entries = fs::read_dir(path).into_iter().flatten().flatten();
    entries.map(|entry| size(&entry.path())).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(folder: &Path) -> (Bin, PathBuf) {
        let folder = dunce::canonicalize(folder).unwrap();
        (Bin::at(folder.join("bin")), folder.join("a b\u{e9}%.txt"))
    }

    #[cfg(unix)]
    #[test]
    fn the_note_follows_the_rules_of_freedesktop_org() {
        let folder = tempfile::tempdir().unwrap();
        let (bin, path) = paths(folder.path());
        for number in ["", ".2"] {
            fs::write(&path, "one").unwrap();
            let kept = bin.put(&path).unwrap();
            let name = format!("a b\u{e9}%{number}.txt");
            assert!(kept.held.ends_with(Path::new("bin/files").join(&name)), "{kept:?}");
            let note = Path::new("bin/info").join(name + ".trashinfo");
            assert!(kept.note.ends_with(note), "{kept:?}");
            let note = fs::read_to_string(&kept.note).unwrap();
            let lines: Vec<_> = note.lines().collect();
            assert_eq!(lines[0], "[Trash Info]");
            assert!(lines[1].starts_with("Path=/") && lines[1].ends_with("/a%20b%C3%A9%25.txt"));
            let time = lines[2].strip_prefix("DeletionDate=").unwrap();
            let time: jiff::civil::DateTime = time.parse().unwrap();
            assert!(time <= now());
        }
    }

    #[cfg(unix)]
    #[test]
    fn each_disk_has_the_bin_at_its_top_unless_it_is_the_one_of_the_home_folder() {
        use std::os::unix::fs::MetadataExt;

        let folder = tempfile::tempdir().unwrap();
        let home = folder.path().join("share/Trash");
        assert_eq!(find_beside(Some(home.clone()), folder.path()), Ok((home, None)));
        let reason = Err("There is no recycle bin for /proc/self".into());
        assert_eq!(find_beside(None, Path::new("/proc/self")), reason);
        let disk = |path: &Path| fs::metadata(path).unwrap().dev();
        if let Ok((bin, Some(top))) = find_beside(Some("/proc/Trash".into()), folder.path()) {
            assert!(bin.starts_with(&top) && folder.path().starts_with(&top), "{bin:?}");
            assert_eq!(disk(&top), disk(folder.path()));
            assert!(top.parent().is_none_or(|above| disk(above) != disk(&top)));
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_long_name_fits() {
        let folder = tempfile::tempdir().unwrap();
        let (bin, path) = paths(folder.path());
        let path = path.with_file_name("\u{e9}".repeat(125) + ".txt");
        fs::write(&path, "one").unwrap();
        let kept = bin.put(&path).unwrap();
        assert_eq!(kept.held.extension(), Some("txt".as_ref()));
        Bin::restore(&kept).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "one");
    }

    #[cfg(windows)]
    #[test]
    fn the_note_is_the_one_of_windows() {
        let folder = tempfile::tempdir().unwrap();
        let (bin, path) = paths(folder.path());
        fs::write(&path, "one").unwrap();
        let kept = bin.put(&path).unwrap();
        let name = |path: &Path| path.file_name().unwrap().to_str().unwrap().to_owned();
        assert_eq!(name(&kept.held).replacen("$R", "$I", 1), name(&kept.note));
        let note = fs::read(&kept.note).unwrap();
        assert_eq!(
            (&note[..8], &note[8..16]),
            (&[2, 0, 0, 0, 0, 0, 0, 0][..], &[3, 0, 0, 0, 0, 0, 0, 0][..])
        );
        let words: Vec<_> =
            note[28..].chunks(2).map(|two| u16::from_le_bytes([two[0], two[1]])).collect();
        assert_eq!(String::from_utf16(&words).unwrap(), format!("{}\0", path.display()));
        assert_eq!(usize::from(note[24]), words.len());
    }

    /// Looks into the real bin of the computer, so it runs only on one that is thrown away.
    #[cfg(windows)]
    #[test]
    fn windows_shows_a_deleted_file_in_its_bin() {
        if env::var_os("CI").is_none() {
            return;
        }
        let folder = tempfile::tempdir().unwrap();
        let path = dunce::canonicalize(folder.path()).unwrap().join("text-editor-test.txt");
        fs::write(&path, "one").unwrap();
        let bin = Bin { folder: None };
        let kept = bin.put(&path).unwrap();
        let list = "(New-Object -ComObject Shell.Application).NameSpace(10).Items() | \
                    ForEach-Object { $_.Path; $_.ExtendedProperty('System.Recycle.DeletedFrom') }";
        let output = std::process::Command::new("powershell")
            .args(["-NoProfile", "-Command", list])
            .output()
            .unwrap();
        let output = String::from_utf8_lossy(&output.stdout).into_owned();
        assert!(output.contains(&*kept.held.to_string_lossy()), "{output}");
        assert!(output.contains(&*path.parent().unwrap().to_string_lossy()), "{output}");
        Bin::restore(&kept).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "one");
        assert!(!is_there(&kept.note) && !is_there(&kept.held));
    }
}
