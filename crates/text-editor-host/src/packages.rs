use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use text_editor_plugin::{hex, sha256};

use crate::writing::write_whole;

/// The stored packages that windows have sent. The file name of each package is its SHA-256.
#[derive(Debug)]
pub struct Packages {
    folder: PathBuf,
}

impl Packages {
    pub fn new(folder: &Path) -> Self {
        Self { folder: folder.join("packages") }
    }

    /// Returns a package, unless it is missing or damaged.
    pub fn get(&self, hash: &[u8; 32]) -> Option<Vec<u8>> {
        fs::read(self.path(hash)).ok().filter(|bytes| sha256(bytes) == *hash)
    }

    /// Stores a package. Two windows can store the same one at the same time, and Windows does not
    /// replace a file that another process is using. The file of the other window is then enough.
    pub fn add(&self, bytes: &[u8]) -> io::Result<()> {
        let hash = sha256(bytes);
        fs::create_dir_all(&self.folder)?;
        match write_whole(&self.path(&hash), bytes) {
            Err(_) if self.get(&hash).is_some() => Ok(()),
            result => result.map(drop),
        }
    }

    fn path(&self, hash: &[u8; 32]) -> PathBuf {
        self.folder.join(format!("{}.tar.gz", hex(hash)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_damaged_package_counts_as_missing() {
        let folder = tempfile::tempdir().unwrap();
        let packages = Packages::new(folder.path());
        let hash = sha256(b"one");
        assert_eq!(packages.get(&hash), None);
        packages.add(b"one").unwrap();
        assert_eq!(packages.get(&hash).unwrap(), b"one");
        fs::write(packages.path(&hash), "two").unwrap();
        assert_eq!(packages.get(&hash), None);
        packages.add(b"one").unwrap();
        assert!(packages.get(&hash).is_some());
    }

    #[test]
    fn a_stored_package_that_cannot_be_replaced_is_not_an_error() {
        let folder = tempfile::tempdir().unwrap();
        let packages = Packages::new(folder.path());
        packages.add(b"one").unwrap();
        let path = packages.path(&sha256(b"one"));
        #[cfg(unix)]
        let set_mode = |path: &Path, mode| {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
        };
        #[cfg(unix)]
        {
            set_mode(&path, 0o400);
            set_mode(&packages.folder, 0o500);
        }
        #[cfg(windows)]
        let reader = {
            use std::os::windows::fs::OpenOptionsExt;
            const FILE_SHARE_READ: u32 = 1;
            fs::OpenOptions::new().read(true).share_mode(FILE_SHARE_READ).open(&path).unwrap()
        };
        let replaced = write_whole(&path, b"one");
        let results = [packages.add(b"one"), packages.add(b"two")];
        #[cfg(unix)]
        set_mode(&packages.folder, 0o700);
        #[cfg(windows)]
        drop(reader);
        assert!(replaced.is_err());
        let [same, other] = results;
        same.unwrap();
        // A new package is still written on Windows, where only the open file is blocked.
        assert_eq!(other.is_err(), cfg!(unix));
    }
}
