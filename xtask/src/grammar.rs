use std::fs;
use std::path::Path;
use std::process::Command;

use serde::Deserialize;
use sha2::{Digest, Sha256};

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Lock {
    name: String,
    version: String,
    commit: String,
    license: String,
    file: Vec<Entry>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    name: String,
    url: String,
    size: usize,
    sha256: String,
}

pub fn check_all(plugins: &Path) -> Result<usize> {
    each_lock(plugins, |folder, lock| check(&folder.join("grammar"), lock))
}

/// Downloads the files in the lock files again. A download with a wrong hash does not replace the
/// old file, and stops the task.
pub fn fetch_all(plugins: &Path) -> Result<usize> {
    each_lock(plugins, |folder, lock| {
        let folder = folder.join("grammar");
        fs::create_dir_all(&folder)?;
        for entry in &lock.file {
            let curl =
                Command::new("curl").args(["-fsSL", "--proto", "=https", &entry.url]).output()?;
            if !curl.status.success() {
                return Err(format!("{}: the download failed", entry.url).into());
            }
            verify(entry, &curl.stdout)?;
            fs::write(folder.join(&entry.name), curl.stdout)?;
        }
        check(&folder, lock)
    })
}

fn each_lock(plugins: &Path, work: impl Fn(&Path, &Lock) -> Result<usize>) -> Result<usize> {
    let mut files = 0;
    for folder in fs::read_dir(plugins)? {
        let folder = folder?.path();
        let path = folder.join("grammar.lock.toml");
        if path.is_file() {
            let lock: Lock = toml::from_str(&fs::read_to_string(path)?)?;
            println!("{} {} ({}, {})", lock.name, lock.version, lock.license, lock.commit);
            files += work(&folder, &lock)?;
        }
    }
    Ok(files)
}

fn check(folder: &Path, lock: &Lock) -> Result<usize> {
    for entry in &lock.file {
        verify(entry, &fs::read(folder.join(&entry.name))?)?;
    }
    for file in fs::read_dir(folder)? {
        let name = file?.file_name();
        if !lock.file.iter().any(|entry| *entry.name == *name) {
            return Err(format!("{} is not in the lock file", name.display()).into());
        }
    }
    Ok(lock.file.len())
}

fn verify(entry: &Entry, bytes: &[u8]) -> Result<()> {
    let found = format!("{:x}", Sha256::digest(bytes));
    if bytes.len() == entry.size && found == entry.sha256 {
        return Ok(());
    }
    let Entry { name, size, sha256, .. } = entry;
    let length = bytes.len();
    Err(format!("{name}: expected {sha256} ({size} bytes), found {found} ({length} bytes)").into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plugin(content: &str, locked: &str) -> tempfile::TempDir {
        let plugins = tempfile::tempdir().unwrap();
        let grammar = plugins.path().join("any/grammar");
        fs::create_dir_all(&grammar).unwrap();
        fs::write(grammar.join("a.wasm"), content).unwrap();
        let sha256 = format!("{:x}", Sha256::digest(locked));
        let lock = format!(
            "name = 'a'\nversion = '1'\ncommit = 'c'\nlicense = 'MIT'\n\
             [[file]]\nname = 'a.wasm'\nurl = 'https://x'\nsize = {}\nsha256 = '{sha256}'\n",
            locked.len()
        );
        fs::write(plugins.path().join("any/grammar.lock.toml"), lock).unwrap();
        plugins
    }

    #[test]
    fn the_files_of_this_repository_match_their_lock() {
        let plugins = Path::new(env!("CARGO_MANIFEST_DIR")).join("../plugins");
        assert_eq!(check_all(&plugins).unwrap(), 6);
    }

    #[test]
    fn a_changed_file_is_found() {
        assert_eq!(check_all(plugin("same", "same").path()).unwrap(), 1);
        assert!(check_all(plugin("othe", "same").path()).is_err());
    }

    #[test]
    fn a_file_outside_the_lock_is_found() {
        let plugins = plugin("same", "same");
        fs::write(plugins.path().join("any/grammar/b.wasm"), "b").unwrap();
        assert!(check_all(plugins.path()).is_err());
    }
}
