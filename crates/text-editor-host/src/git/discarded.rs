//! The changes that the user has discarded in the Git view. Each of them stays here for 30 days as a
//! patch, which `git apply` can apply again.

use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use text_editor_protocol::Problem;

use crate::bin::Kept;
use crate::files::system;

const KEPT_FOR: Duration = Duration::from_hours(30 * 24);

/// The second line of a file with changes that were staged.
const STAGED: &str = "From the staged changes";
/// The start of a line with the place of a new file or folder in the recycle bin. No line of a patch
/// starts like this.
const IN_BIN: &str = "In the recycle bin: ";

/// The folder with the patches. The name of each file starts with its time in seconds.
#[derive(Clone, Debug)]
pub struct Discarded {
    folder: PathBuf,
}

/// The kept changes of one discard.
#[derive(Clone, Debug)]
pub struct Record {
    pub path: PathBuf,
    pub is_staged: bool,
    /// The new files and folders in the recycle bin.
    pub in_bin: Vec<Kept>,
    /// The patch of each file.
    pub patches: Vec<Vec<u8>>,
    /// The time since the discard.
    pub age: Duration,
}

impl Discarded {
    pub fn new(data: &Path) -> Self {
        Self { folder: data.join("discarded") }
    }

    /// Writes the changes in a repository to a new file, and returns its ID. If this fails, no file stays.
    pub fn write(
        &self,
        repository: &str,
        is_staged: bool,
        add: impl FnOnce(&mut File) -> Result<(), Problem>,
    ) -> Result<(String, File), Problem> {
        self.forget_old();
        let (id, mut file) = self.create(repository, is_staged).map_err(system)?;
        let result = add(&mut file).and_then(|()| file.sync_all().map_err(system));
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
        self.make_folder()?;
        let now = seconds();
        for number in 1.. {
            let id = format!("{now}-{number}");
            match File::create_new(self.path(&id)) {
                Ok(mut file) => {
                    // Git skips all lines before the first diff.
                    writeln!(file, "{}", head(repository))?;
                    if is_staged {
                        writeln!(file, "{STAGED}")?;
                    }
                    writeln!(file)?;
                    return Ok((id, file));
                }
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
        }
        Err(ErrorKind::AlreadyExists.into())
    }

    fn path(&self, id: &str) -> PathBuf {
        self.folder.join(format!("{id}.patch"))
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
        fs::rename(self.path(id), self.folder.join(format!("{id}.restored.patch")))
    }

    /// Deletes a file whose changes were not discarded in the end.
    pub fn delete(&self, id: &str) {
        let _ = fs::remove_file(self.path(id));
    }

    /// Deletes the patches that are older than 30 days.
    fn forget_old(&self) {
        let files = fs::read_dir(&self.folder).into_iter().flatten().flatten();
        for file in files {
            let name = file.file_name();
            let time = name.to_str().and_then(|name| name.split_once('-')?.0.parse().ok());
            let is_old = |time: u64| time.saturating_add(KEPT_FOR.as_secs()) < seconds();
            if time.is_some_and(is_old) {
                let _ = fs::remove_file(file.path());
            }
        }
    }

    /// Creates the folder. Only the user can read it, because a discarded file can be a private one.
    fn make_folder(&self) -> io::Result<()> {
        let mut folder = fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut folder, 0o700);
        folder.recursive(true).create(&self.folder)
    }
}

impl Record {
    fn read(path: PathBuf, text: &[u8], age: Duration) -> Self {
        let mut record =
            Self { path, is_staged: false, in_bin: Vec::new(), patches: Vec::new(), age };
        for (index, line) in text.split_inclusive(|byte| *byte == b'\n').enumerate() {
            let start = |start: &str| line.strip_prefix(start.as_bytes());
            if index == 1 && start(STAGED).is_some() {
                record.is_staged = true;
            } else if let Some(place) = start(IN_BIN) {
                record.in_bin.extend(serde_json::from_slice::<Kept>(place));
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
        kept.forget_old();
        assert_eq!(count(), 4);
        assert!(!kept.folder.join(format!("{}-1.patch", seconds() - 31 * day)).exists());
    }
}
