use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;

use flate2::read::GzDecoder;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tar::Archive;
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
    /// The path of the file in the `.tgz` archive at the URL. Without it, the URL is the one of the
    /// file itself.
    member: Option<String>,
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
    // Several files can be members of the same archive.
    let mut archives = BTreeMap::new();
    for (folder, lock) in &locks {
        for entry in &lock.file {
            let bytes = match &entry.member {
                None => download(&entry.url)?,
                Some(member) => {
                    if !archives.contains_key(&entry.url) {
                        archives.insert(&entry.url, download(&entry.url)?);
                    }
                    extract(&archives[&entry.url], member, entry.size)
                        .map_err(|error| format!("{}: {error}", entry.url))?
                }
            };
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

/// Returns a file in a `.tgz` archive. It reads at most one byte more than the expected size, so that
/// `verify` finds a file that is too large.
fn extract(archive: &[u8], member: &str, size: usize) -> Result<Vec<u8>> {
    for file in Archive::new(GzDecoder::new(archive)).entries()? {
        let file = file?;
        if file.header().entry_type().is_file() && *file.path_bytes() == *member.as_bytes() {
            let mut bytes = Vec::new();
            file.take(size as u64 + 1).read_to_end(&mut bytes)?;
            return Ok(bytes);
        }
    }
    Err(format!("the archive lacks {member}").into())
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
    use flate2::Compression;
    use flate2::write::GzEncoder;
    use tar::{Builder, Header};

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

    /// A `.tgz` archive with these files.
    fn archive(files: &[(&str, &str)]) -> Vec<u8> {
        let mut archive = Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
        for (name, content) in files {
            let mut header = Header::new_ustar();
            header.set_size(content.len() as u64);
            archive.append_data(&mut header, name, content.as_bytes()).unwrap();
        }
        archive.into_inner().unwrap().finish().unwrap()
    }

    #[test]
    fn a_file_comes_out_of_an_archive() {
        let plugins = plugin("old", "new");
        let grammar = plugins.path().join("languages/any/grammar");
        let path = plugins.path().join("languages/any/grammar.lock.toml");
        let lock = fs::read_to_string(&path).unwrap();
        let second = lock.split_once("[[file]]").unwrap().1.replace("a.wasm", "b.wasm");
        let lock = format!("{lock}member = 'package/a.wasm'\n[[file]]{second}member = 'b'\n");
        fs::write(&path, lock).unwrap();
        let content = |name: &str| fs::read_to_string(grammar.join(name)).ok();
        let fetch = |files: &[(&str, &str)]| {
            let count = std::cell::Cell::new(0);
            let fetched = fetch(plugins.path(), |url| {
                assert_eq!(url, "https://any");
                count.set(count.get() + 1);
                Ok(archive(files))
            });
            assert_eq!(count.get(), 1, "one download is enough for both files");
            fetched.map_err(|error| error.to_string())
        };

        let missing = fetch(&[("package/a.wasm", "new"), ("a.wasm", "new")]);
        assert_eq!(missing.unwrap_err(), "https://any: the archive lacks b");
        for wrong in ["bad", "new and longer"] {
            let error = fetch(&[("package/a.wasm", "new"), ("b", wrong)]).unwrap_err();
            assert!(error.starts_with("b.wasm: expected "), "{error}");
        }
        assert_eq!((content("a.wasm"), content("b.wasm")), (Some("old".into()), None));

        assert_eq!(fetch(&[("other", "1"), ("b", "new"), ("package/a.wasm", "new")]), Ok(2));
        assert_eq!(
            (content("a.wasm"), content("b.wasm")),
            (Some("new".into()), Some("new".into()))
        );
        let damaged = super::fetch(plugins.path(), |_| Ok(b"no archive".to_vec()));
        assert!(damaged.unwrap_err().to_string().starts_with("https://any: "));
    }
}
