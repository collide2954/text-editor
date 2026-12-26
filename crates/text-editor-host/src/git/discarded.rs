//! The changes that the user has discarded in the Git view. Each of them stays here for 30 days as a
//! patch, which `git apply` can apply again.

use std::fs::{self, File};
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const KEPT_FOR: Duration = Duration::from_secs(30 * 24 * 60 * 60);

/// The folder with the patches. The name of each file starts with its time in seconds.
#[derive(Clone, Debug)]
pub struct Discarded {
    folder: PathBuf,
}

impl Discarded {
    pub fn new(data: &Path) -> Self {
        Self { folder: data.join("discarded") }
    }

    /// Creates a file for the changes in a repository.
    pub fn create(&self, repository: &str) -> io::Result<File> {
        self.make_folder()?;
        let now = seconds();
        for number in 1.. {
            let path = self.folder.join(format!("{now}-{number}.patch"));
            match File::create_new(path) {
                Ok(mut file) => {
                    // Git skips all lines before the first diff.
                    writeln!(file, "Discarded in {}\n", repository.replace(['\r', '\n'], " "))?;
                    return Ok(file);
                }
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
        }
        Err(ErrorKind::AlreadyExists.into())
    }

    /// Deletes the patches that are older than 30 days.
    pub fn forget_old(&self) {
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
        kept.create("/a\nb").unwrap();
        kept.create("/a").unwrap();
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
