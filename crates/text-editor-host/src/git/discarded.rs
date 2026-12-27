//! The changes that the user has discarded in the Git view. Each of them stays here for 30 days as a
//! patch, which `git apply` can apply again, and with exact copies of the old files.

use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use text_editor_protocol::Problem;

use super::originals::Original;
use crate::bin::Kept;
use crate::files::system;

const KEPT_FOR: Duration = Duration::from_hours(30 * 24);

/// The second line of a file with changes that were staged.
const STAGED: &str = "From the staged changes";
/// The start of a line with the place of a new file or folder in the recycle bin. No line of a patch
/// starts like this.
const IN_BIN: &str = "In the recycle bin: ";
/// The start of a line with the exact copy of an old file. A later line for the same file replaces it.
const ORIGINAL: &str = "The exact file: ";

/// The folder with the patches, and the one with the copies of the old files. The name of each entry
/// starts with its time in seconds.
#[derive(Clone, Debug)]
pub struct Discarded {
    folder: PathBuf,
    originals: PathBuf,
}

/// The kept changes of one discard.
#[derive(Clone, Debug)]
pub struct Record {
    pub path: PathBuf,
    pub is_staged: bool,
    /// The new files and folders in the recycle bin.
    pub in_bin: Vec<Kept>,
    pub originals: Vec<Original>,
    /// The patch of each file.
    pub patches: Vec<Vec<u8>>,
    /// The time since the discard.
    pub age: Duration,
}

impl Discarded {
    pub fn new(data: &Path) -> Self {
        Self { folder: data.join("discarded"), originals: data.join("originals") }
    }

    /// Writes the changes in a repository to a new file, and returns its ID. `add` gets the ID and the
    /// file. If this fails, no file stays.
    pub fn write(
        &self,
        repository: &str,
        is_staged: bool,
        add: impl FnOnce(&str, &mut File) -> Result<(), Problem>,
    ) -> Result<(String, File), Problem> {
        self.forget_old();
        let (id, mut file) = self.create(repository, is_staged).map_err(system)?;
        let result = add(&id, &mut file).and_then(|()| file.sync_all().map_err(system));
        if let Err(problem) = result {
            // Windows deletes a file only after its end of use.
            drop(file);
            self.delete(&id);
            return Err(problem);
        }
        Ok((id, file))
    }

    /// Creates a file for the changes in a repository, and returns its ID.
    fn create(&self, repository: &str, is_staged: bool) -> io::Result<(String, File)> {
        make_folder(&self.folder)?;
        let now = seconds();
        for number in 1.. {
            let id = format!("{now}-{number}");
            // The copies of a discard that is back stay under its ID.
            if self.restored(&id).try_exists()? {
                continue;
            }
            match File::create_new(self.path(&id)) {
                Ok(mut file) => {
                    // Git skips all lines before the first diff.
                    let staged = if is_staged { format!("{STAGED}\n") } else { String::new() };
                    let written = writeln!(file, "{}\n{staged}", head(repository));
                    if let Err(error) =
                        written.and_then(|()| make_folder(&self.originals.join(&id)))
                    {
                        self.delete(&id);
                        return Err(error);
                    }
                    return Ok((id, file));
                }
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
        }
        Err(ErrorKind::AlreadyExists.into())
    }

    /// Returns the place for the exact copy of the file with this number.
    pub fn place(&self, id: &str, number: usize) -> PathBuf {
        self.originals.join(id).join(number.to_string())
    }

    fn path(&self, id: &str) -> PathBuf {
        self.folder.join(format!("{id}.patch"))
    }

    /// Returns the path of a discard whose changes are back.
    fn restored(&self, id: &str) -> PathBuf {
        self.folder.join(format!("{id}.restored.patch"))
    }

    /// Returns the ID of the last discard in a repository that is not back yet.
    pub fn last(&self, repository: &str) -> Option<String> {
        let files = fs::read_dir(&self.folder).into_iter().flatten().flatten();
        let ids = files.filter_map(|file| {
            let name = file.file_name();
            let id = name.to_str()?.strip_suffix(".patch")?;
            Some((numbers(id)?, id.to_owned()))
        });
        let mut ids: Vec<_> = ids.collect();
        ids.sort_unstable();
        let is_own = |id: &String| {
            let mut line = Vec::new();
            let file = File::open(self.path(id));
            let read = file.and_then(|file| BufReader::new(file).read_until(b'\n', &mut line));
            read.is_ok() && line.trim_ascii_end() == head(repository).trim_ascii_end().as_bytes()
        };
        ids.into_iter().rev().map(|(_, id)| id).find(is_own)
    }

    /// Reads a discard, or returns `None` if the ID is not valid.
    pub fn read(&self, id: &str) -> Option<io::Result<Record>> {
        let (time, _) = numbers(id)?;
        let age = Duration::from_secs(seconds().saturating_sub(time));
        let path = self.path(id);
        Some(fs::read(&path).map(|text| Record::read(path, &text, age)))
    }

    /// Notes that the changes of a discard are back. The file stays for the rest of its 30 days.
    pub fn finish(&self, id: &str) -> io::Result<()> {
        fs::rename(self.path(id), self.restored(id))
    }

    /// Deletes a file whose changes were not discarded in the end.
    pub fn delete(&self, id: &str) {
        let _ = fs::remove_file(self.path(id));
        let _ = fs::remove_dir_all(self.originals.join(id));
    }

    /// Deletes the patches and copies that are older than 30 days.
    fn forget_old(&self) {
        let entries = [&self.folder, &self.originals].map(fs::read_dir);
        for file in entries.into_iter().flatten().flatten().flatten() {
            let name = file.file_name();
            let time = name.to_str().and_then(|name| name.split_once('-')?.0.parse().ok());
            let is_old = |time: u64| time.saturating_add(KEPT_FOR.as_secs()) < seconds();
            if time.is_some_and(is_old) {
                let path = file.path();
                let _ =
                    if path.is_dir() { fs::remove_dir_all(path) } else { fs::remove_file(path) };
            }
        }
    }
}

/// Creates a folder. Only the user can read it, because a discarded file can be a private one.
fn make_folder(path: &Path) -> io::Result<()> {
    let mut folder = fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut folder, 0o700);
    folder.recursive(true).create(path)
}

impl Record {
    fn read(path: PathBuf, text: &[u8], age: Duration) -> Self {
        let mut record = Self {
            path,
            is_staged: false,
            in_bin: Vec::new(),
            originals: Vec::new(),
            patches: Vec::new(),
            age,
        };
        for (index, line) in text.split_inclusive(|byte| *byte == b'\n').enumerate() {
            let start = |start: &str| line.strip_prefix(start.as_bytes());
            if index == 1 && start(STAGED).is_some() {
                record.is_staged = true;
            } else if let Some(place) = start(IN_BIN) {
                record.in_bin.extend(serde_json::from_slice::<Kept>(place));
            } else if let Some(original) = start(ORIGINAL) {
                if let Ok(original) = serde_json::from_slice::<Original>(original) {
                    record.originals.retain(|other| other.path != original.path);
                    record.originals.push(original);
                }
            } else if start("diff --git ").is_some() {
                record.patches.push(line.to_vec());
            } else if let Some(patch) = record.patches.last_mut() {
                patch.extend(line);
            }
        }
        record
    }
}

/// Adds the place of a new file or folder in the recycle bin to its discard. Without this line, the
/// user can still get it from there.
pub fn note_place(file: &mut File, kept: &Kept) {
    if let Ok(place) = serde_json::to_string(kept) {
        let _ = writeln!(file, "{IN_BIN}{place}");
    }
}

/// Adds the exact copy of an old file to its discard.
pub fn note_original(file: &mut File, original: &Original) -> io::Result<()> {
    writeln!(file, "{ORIGINAL}{}", serde_json::to_string(original)?)
}

fn head(repository: &str) -> String {
    format!("Discarded in {}", repository.replace(['\r', '\n'], " "))
}

/// Returns the time and the number in an ID.
fn numbers(id: &str) -> Option<(u64, u64)> {
    let (time, number) = id.split_once('-')?;
    let is_number = |text: &str| text.bytes().all(|byte| byte.is_ascii_digit());
    Some((time, number))
        .filter(|(time, number)| is_number(time) && is_number(number))
        .and_then(|(time, number)| Some((time.parse().ok()?, number.parse().ok()?)))
}

fn seconds() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_patch_stays_for_30_days() {
        let data = tempfile::tempdir().unwrap();
        let kept = Discarded::new(data.path());
        kept.forget_old();
        kept.create("/a\nb", false).unwrap();
        kept.create("/a", true).unwrap();
        let day = 24 * 60 * 60;
        for age in [29, 31] {
            fs::write(kept.folder.join(format!("{}-1.patch", seconds() - age * day)), "").unwrap();
        }
        fs::write(kept.folder.join("notes-1.txt"), "").unwrap();
        let count = || fs::read_dir(&kept.folder).unwrap().count();
        assert_eq!(count(), 5);
        let old = kept.place(&format!("{}-1", seconds() - 31 * day), 0);
        fs::create_dir(old.parent().unwrap()).unwrap();
        fs::write(&old, "old").unwrap();
        kept.forget_old();
        assert_eq!(count(), 4);
        assert!(!kept.folder.join(format!("{}-1.patch", seconds() - 31 * day)).exists());
        assert_eq!(fs::read_dir(&kept.originals).unwrap().count(), 2);
    }

    #[test]
    fn a_later_discard_does_not_get_the_id_of_one_that_is_back() {
        let data = tempfile::tempdir().unwrap();
        let kept = Discarded::new(data.path());
        // Several of them are in the same second.
        for _ in 0..5 {
            let (id, _) = kept.create("/a", false).unwrap();
            assert_eq!(kept.last("/a"), Some(id.clone()));
            let place = kept.place(&id, 0);
            assert!(!place.exists());
            fs::write(place, "old").unwrap();
            kept.finish(&id).unwrap();
        }
        assert_eq!(fs::read_dir(&kept.originals).unwrap().count(), 5);
    }
}
