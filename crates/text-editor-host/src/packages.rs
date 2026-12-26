use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use text_editor_plugin::{hex, sha256};

use crate::files::write_whole;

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

    pub fn add(&self, bytes: &[u8]) -> io::Result<()> {
        fs::create_dir_all(&self.folder)?;
        write_whole(&self.path(&sha256(bytes)), bytes).map(drop)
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
}
