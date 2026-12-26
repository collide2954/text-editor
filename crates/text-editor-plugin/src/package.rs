use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use flate2::bufread::GzDecoder;
use flate2::{Compression, GzBuilder};
use semver::Version;
use sha2::{Digest, Sha256};
use tar::{Archive, Builder, Header};

use crate::keys::KeysFile;
use crate::manifest::{Manifest, is_id};
use crate::mode_line::ModeLineFile;
use crate::theme::ThemeFile;

pub const LONGEST_PACKAGE: usize = 32 * 1024 * 1024;
const LONGEST_CONTENT: usize = 64 * 1024 * 1024;
const MOST_FILES: usize = 200;
const LONGEST_PATH: usize = 100;
const MANIFEST: &str = "plugin.toml";
/// The folder in a plugin with the crate of its code.
pub const SOURCE: &str = "code";
/// The first bytes of a WebAssembly file.
const WEBASSEMBLY: &[u8] = b"\0asm";
/// The code for an unknown operating system in a gzip header.
const NO_SYSTEM: u8 = 255;

type Result<T> = std::result::Result<T, String>;

/// A plugin package with its files by name. The files are never extracted to the disk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Package {
    pub manifest: Manifest,
    files: BTreeMap<String, Vec<u8>>,
}

impl Package {
    /// Reads a package. It returns an error for everything that a plugin does not need, such as
    /// links, unusual file names and programs for one operating system.
    pub fn read(bytes: &[u8]) -> Result<Self> {
        let content = unpack(bytes)?;
        let mut files = BTreeMap::new();
        // Without `raw`, a GNU or PAX extension entry could change the name of the next entry.
        for entry in Archive::new(content.as_slice()).entries().map_err(damaged)?.raw(true) {
            let mut entry = entry.map_err(damaged)?;
            let name = String::from_utf8_lossy(&entry.path_bytes()).into_owned();
            if !entry.header().entry_type().is_file() {
                return Err(format!("{name:?} in the package is not a regular file"));
            }
            check_name(&name)?;
            let mut file = Vec::new();
            entry.read_to_end(&mut file).map_err(damaged)?;
            if file.len() as u64 != entry.size() {
                return Err("the package is truncated".into());
            }
            if !is_portable(&file) {
                return Err(format!("{name} is not text or WebAssembly"));
            }
            if files.insert(name.clone(), file).is_some() {
                return Err(format!("the package contains {name} twice"));
            }
            if files.len() > MOST_FILES {
                return Err("the package has too many files".into());
            }
        }
        let text = files.get(MANIFEST).ok_or("the package lacks plugin.toml")?;
        let text = std::str::from_utf8(text).map_err(|_| "its plugin.toml is not UTF-8 text")?;
        let package = Self { manifest: Manifest::read(text)?, files };
        for grammar in &package.manifest.grammars {
            package.file(&grammar.wasm)?;
            for queries in grammar.highlights.iter().chain(&grammar.injections) {
                package.text(queries)?;
            }
        }
        if let Some(tests) = &package.manifest.tests {
            package.text(&tests.query)?;
        }
        if let Some(code) = &package.manifest.code
            && !package.file(&code.wasm)?.starts_with(WEBASSEMBLY)
        {
            return Err(format!("{} is not WebAssembly", code.wasm));
        }
        package.theme()?;
        package.keys()?;
        package.mode_lines()?;
        Ok(package)
    }

    /// Returns the theme of the plugin, if it has one.
    pub fn theme(&self) -> Result<Option<ThemeFile>> {
        let name = self.manifest.theme.as_ref();
        name.map(|name| ThemeFile::read(self.text(name)?)).transpose()
    }

    /// Returns the key table of the plugin, if it has one.
    pub fn keys(&self) -> Result<Option<KeysFile>> {
        let name = self.manifest.keys.as_ref();
        name.map(|name| KeysFile::read(self.text(name)?)).transpose()
    }

    /// Returns the mode lines of the plugin with their names. The first one is the default.
    pub fn mode_lines(&self) -> Result<Vec<(String, ModeLineFile)>> {
        let read = |file: &String| {
            let name = file.strip_suffix(".toml").filter(|name| is_id(name));
            let name = name.ok_or_else(|| {
                format!("{file} is not the name of a mode line, such as status-bar.toml")
            })?;
            let own = ModeLineFile::read(self.text(file)?);
            Ok((name.to_owned(), own.map_err(|error| format!("{file}: {error}"))?))
        };
        self.manifest.mode_lines.iter().map(read).collect()
    }

    pub fn file(&self, name: &str) -> Result<&[u8]> {
        self.files.get(name).map(Vec::as_slice).ok_or_else(|| format!("the package lacks {name}"))
    }

    pub fn text(&self, name: &str) -> Result<&str> {
        std::str::from_utf8(self.file(name)?).map_err(|_| format!("{name} is not UTF-8 text"))
    }
}

/// Creates a package. The same files always produce the same bytes.
pub fn pack(files: &BTreeMap<String, Vec<u8>>) -> Result<(Package, Vec<u8>)> {
    let writer = GzBuilder::new().operating_system(NO_SYSTEM);
    let mut archive = Builder::new(writer.write(Vec::new(), Compression::best()));
    for (name, file) in files {
        check_name(name)?;
        let mut header = Header::new_ustar();
        header.set_mode(0o644);
        header.set_size(file.len() as u64);
        archive
            .append_data(&mut header, name, file.as_slice())
            .map_err(|error| error.to_string())?;
    }
    let packed = archive.into_inner().and_then(flate2::write::GzEncoder::finish);
    let packed = packed.map_err(|error| error.to_string())?;
    Ok((Package::read(&packed)?, packed))
}

/// Packs a WebAssembly file as the code of a plugin. The nearest `plugin.toml` in its folder or above
/// it is the manifest, and has the other files of the plugin beside it.
pub fn pack_code(wasm: &Path) -> Result<(Package, Vec<u8>)> {
    let read = |path: &Path| {
        let is_long = fs::metadata(path).is_ok_and(|data| data.len() > LONGEST_CONTENT as u64);
        if is_long {
            return Err(format!("{} is too large", path.display()));
        }
        fs::read(path).map_err(|error| format!("{}: {error}", path.display()))
    };
    let folder = wasm.ancestors().skip(1).find(|folder| folder.join(MANIFEST).is_file());
    let folder = folder.ok_or("no plugin.toml is in its folder or in a folder above it")?;
    let text = read(&folder.join(MANIFEST))?;
    let manifest = String::from_utf8(text).map_err(|_| "its plugin.toml is not UTF-8 text")?;
    let own = Manifest::read(&manifest)?;
    let code = own.code.as_ref().ok_or("its plugin.toml does not have a [code] table")?;
    let mut files = BTreeMap::from([(code.wasm.clone(), read(wasm)?)]);
    for name in own.files() {
        check_name(name)?;
        files.insert(name.to_owned(), read(&folder.join(name))?);
    }
    files.insert(MANIFEST.to_owned(), manifest.into_bytes());
    pack(&files)
}

/// Packs the files in a folder and its subfolders, without the source of the code.
pub fn pack_folder(folder: &Path) -> Result<(Package, Vec<u8>)> {
    pack(&files_in(folder)?)
}

/// Returns all files in a folder and its subfolders, by their names in a package. The source of the
/// code stays out, because a package has only the compiled code.
pub fn files_in(folder: &Path) -> Result<BTreeMap<String, Vec<u8>>> {
    let mut files = BTreeMap::new();
    collect(folder, "", &mut files).map_err(|error| format!("{}: {error}", folder.display()))?;
    Ok(files)
}

fn collect(
    folder: &Path,
    before: &str,
    files: &mut BTreeMap<String, Vec<u8>>,
) -> std::io::Result<()> {
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let name = format!("{before}{}", entry.file_name().to_string_lossy());
        if name == SOURCE {
            continue;
        }
        if entry.file_type()?.is_dir() {
            collect(&entry.path(), &format!("{name}/"), files)?;
        } else {
            files.insert(name, fs::read(entry.path())?);
        }
    }
    Ok(())
}

/// Returns the folders of all plugins in the folder `plugins` of a repository, in the order of their
/// paths. It has a folder for each type of plugin, such as `languages`.
pub fn plugin_folders(plugins: &Path) -> Result<Vec<PathBuf>> {
    let inside = |folder: &Path| -> Result<Vec<PathBuf>> {
        let entries = fs::read_dir(folder).and_then(|entries| {
            entries.map(|entry| entry.map(|entry| entry.path())).collect::<std::io::Result<_>>()
        });
        entries.map_err(|error| format!("{}: {error}", folder.display()))
    };
    let mut folders = Vec::new();
    for folder in inside(plugins)?.iter().filter(|folder| folder.is_dir()) {
        folders.extend(inside(folder)?.into_iter().filter(|path| path.join(MANIFEST).is_file()));
    }
    folders.sort();
    Ok(folders)
}

/// Returns the folder of a plugin in the folder `plugins` of a repository.
pub fn plugin_folder(plugins: &Path, id: &str) -> Result<PathBuf> {
    let mut folders = plugin_folders(plugins)?.into_iter();
    folders
        .find(|folder| folder.file_name().is_some_and(|name| name == id))
        .ok_or_else(|| format!("the plugin {id} is not in {}", plugins.display()))
}

/// Returns the file name of a package.
pub fn file_name(id: &str, version: &Version) -> String {
    format!("{id}-{version}.tar.gz")
}

pub fn sha256(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

pub fn hex(hash: &[u8]) -> String {
    hash.iter().fold(String::new(), |mut text, byte| {
        let _ = write!(text, "{byte:02x}");
        text
    })
}

/// Parses a SHA-256 of 64 hexadecimal digits, as [`hex`] writes it.
pub fn unhex(text: &str) -> Option<[u8; 32]> {
    let mut hash = [0; 32];
    if text.len() != 64 || !text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    for (place, byte) in hash.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[2 * place..2 * place + 2], 16).ok()?;
    }
    Some(hash)
}

fn unpack(bytes: &[u8]) -> Result<Vec<u8>> {
    if bytes.len() > LONGEST_PACKAGE {
        return Err("the package is too large".into());
    }
    let mut reader = GzDecoder::new(bytes).take(LONGEST_CONTENT as u64 + 1);
    let mut content = Vec::new();
    reader.read_to_end(&mut content).map_err(damaged)?;
    if content.len() > LONGEST_CONTENT {
        return Err("the unpacked package is too large".into());
    }
    if !reader.into_inner().into_inner().is_empty() {
        return Err("the package has trailing data".into());
    }
    Ok(content)
}

/// Whether a file is WebAssembly, or text that no system runs as a script. The same package has to
/// work on each operating system.
fn is_portable(file: &[u8]) -> bool {
    let is_text = || !file.contains(&0) && std::str::from_utf8(file).is_ok();
    file.starts_with(WEBASSEMBLY) || !file.starts_with(b"#!") && is_text()
}

fn check_name(name: &str) -> Result<()> {
    let is_plain = |c: char| c.is_ascii_alphanumeric() || ['.', '-', '_'].contains(&c);
    let is_part = |part: &str| !["", ".", ".."].contains(&part) && part.chars().all(is_plain);
    if name.len() <= LONGEST_PATH && name.split('/').all(is_part) {
        return Ok(());
    }
    Err(format!("the package has a file with the invalid name {name:?}"))
}

#[expect(clippy::needless_pass_by_value, reason = "`map_err` passes the error by value")]
fn damaged(error: std::io::Error) -> String {
    format!("the package is damaged: {error}")
}
