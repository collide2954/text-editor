use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::Deserialize;
use sha2::{Digest, Sha256};
use text_editor_plugin::plugin_folders;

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
    check_locks(&locks(plugins)?)
}

fn check_locks(locks: &[(PathBuf, Lock)]) -> Result<usize> {
    locks.iter().map(|(folder, lock)| check(folder, lock)).sum()
}

/// Downloads the files in the lock files again. A download that fails or has a wrong hash stops the
/// task before it replaces a file.
pub fn fetch_all(plugins: &Path) -> Result<usize> {
    fetch(plugins, |url| {
        let curl = Command::new("curl").args(["-fsSL", "--proto", "=https", url]).output()?;
        if !curl.status.success() {
            return Err(format!("{url}: the download failed").into());
        }
        Ok(curl.stdout)
    })
}

fn fetch(plugins: &Path, download: impl Fn(&str) -> Result<Vec<u8>>) -> Result<usize> {
    let locks = locks(plugins)?;
    let mut files = Vec::new();
    for (folder, lock) in &locks {
        for entry in &lock.file {
            let bytes = download(&entry.url)?;
            verify(entry, &bytes)?;
            files.push((folder, &entry.name, bytes));
        }
    }
    for (folder, name, bytes) in files {
        fs::create_dir_all(folder)?;
        fs::write(folder.join(name), bytes)?;
    }
    check_locks(&locks)
}

/// Returns each lock file, with the folder that its files belong in. `grammar.lock.toml` is for the
/// folder `grammar`. A plugin with grammars from several repositories has one of each per repository.
fn locks(plugins: &Path) -> Result<Vec<(PathBuf, Lock)>> {
    let mut locks = Vec::new();
    for plugin in plugin_folders(plugins)? {
        for file in fs::read_dir(plugin)? {
            let path = file?.path();
            let folder = path.to_str().and_then(|path| path.strip_suffix(".lock.toml"));
            let Some(folder) = folder else { continue };
            let lock: Lock = toml::from_str(&fs::read_to_string(&path)?)?;
            println!("{} {} ({}, {})", lock.name, lock.version, lock.license, lock.commit);
            locks.push((folder.into(), lock));
        }
    }
    Ok(locks)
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
        add(plugins.path(), "any", content, locked);
        plugins
    }

    /// Adds a plugin with one file, which has the URL `https://{name}`.
    fn add(plugins: &Path, name: &str, content: &str, locked: &str) {
        let plugin = plugins.join("languages").join(name);
        let grammar = plugin.join("grammar");
        fs::create_dir_all(&grammar).unwrap();
        fs::write(plugin.join("plugin.toml"), "").unwrap();
        fs::write(grammar.join("a.wasm"), content).unwrap();
        let sha256 = format!("{:x}", Sha256::digest(locked));
        let lock = format!(
            "name = 'a'\nversion = '1'\ncommit = 'c'\nlicense = 'MIT'\n\
             [[file]]\nname = 'a.wasm'\nurl = 'https://{name}'\nsize = {}\nsha256 = '{sha256}'\n",
            locked.len()
        );
        fs::write(plugin.join("grammar.lock.toml"), lock).unwrap();
    }

    #[test]
    fn the_files_of_this_repository_match_their_lock() {
        let plugins = Path::new(env!("CARGO_MANIFEST_DIR")).join("../plugins");
        assert_eq!(check_all(&plugins).unwrap(), 19);
    }

    #[test]
    fn a_changed_file_is_found() {
        assert_eq!(check_all(plugin("same", "same").path()).unwrap(), 1);
        assert!(check_all(plugin("othe", "same").path()).is_err());
    }

    #[test]
    fn a_file_outside_the_lock_is_found() {
        let plugins = plugin("same", "same");
        fs::write(plugins.path().join("languages/any/grammar/b.wasm"), "b").unwrap();
        assert!(check_all(plugins.path()).is_err());
    }

    #[test]
    fn a_wrong_download_changes_no_file() {
        let plugins = tempfile::tempdir().unwrap();
        for name in ["one", "two", "three"] {
            add(plugins.path(), name, "old", "new");
        }
        let content = |name: &str| {
            let plugin = plugins.path().join("languages").join(name);
            fs::read_to_string(plugin.join("grammar/a.wasm")).unwrap()
        };
        for wrong in ["https://one", "https://two", "https://three"] {
            let fetched = fetch(plugins.path(), |url| {
                Ok(if url == wrong { b"bad".to_vec() } else { b"new".to_vec() })
            });
            assert!(fetched.unwrap_err().to_string().starts_with("a.wasm: expected "));
            assert_eq!(["one", "two", "three"].map(content), ["old"; 3]);
        }
        assert_eq!(fetch(plugins.path(), |_| Ok(b"new".to_vec())).unwrap(), 3);
        assert_eq!(["one", "two", "three"].map(content), ["new"; 3]);
    }
}
