use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::io::Read;
use std::path::Path;

use flate2::bufread::GzDecoder;
use flate2::{Compression, GzBuilder};
use semver::Version;
use sha2::{Digest, Sha256};
use tar::{Archive, Builder, Header};

use crate::manifest::Manifest;

pub const LONGEST_PACKAGE: usize = 32 * 1024 * 1024;
const LONGEST_CONTENT: usize = 64 * 1024 * 1024;
const MOST_FILES: usize = 200;
const LONGEST_PATH: usize = 100;
const MANIFEST: &str = "plugin.toml";
/// The number for an unknown system in the head of a packed file.
const NO_SYSTEM: u8 = 255;

type Result<T> = std::result::Result<T, String>;

/// The files of a plugin by their name. They are never written to the disk one by one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Package {
    pub manifest: Manifest,
    files: BTreeMap<String, Vec<u8>>,
}

impl Package {
    /// Reads a package and refuses all that a plugin does not need.
    pub fn read(bytes: &[u8]) -> Result<Self> {
        let content = unpack(bytes)?;
        let mut files = BTreeMap::new();
        // Without `raw`, an entry could give another one a longer name.
        for entry in Archive::new(content.as_slice()).entries().map_err(damaged)?.raw(true) {
            let mut entry = entry.map_err(damaged)?;
            let name = String::from_utf8_lossy(&entry.path_bytes()).into_owned();
            if !entry.header().entry_type().is_file() {
                return Err(format!("{name:?} in the package is not a plain file"));
            }
            check_name(&name)?;
            let mut file = Vec::new();
            entry.read_to_end(&mut file).map_err(damaged)?;
            if file.len() as u64 != entry.size() {
                return Err("the package ends too early".into());
            }
            if files.insert(name.clone(), file).is_some() {
                return Err(format!("the package has {name} twice"));
            }
            if files.len() > MOST_FILES {
                return Err("the package has too many files".into());
            }
        }
        let text = files.get(MANIFEST).ok_or("the package has no plugin.toml")?;
        let text = std::str::from_utf8(text).map_err(|_| "its plugin.toml is not text")?;
        let package = Self { manifest: Manifest::read(text)?, files };
        if let Some(grammar) = &package.manifest.grammar {
            package.file(&grammar.wasm)?;
            package.text(&grammar.highlights)?;
        }
        if let Some(tests) = &package.manifest.tests {
            package.text(&tests.query)?;
        }
        Ok(package)
    }

    pub fn file(&self, name: &str) -> Result<&[u8]> {
        self.files.get(name).map(Vec::as_slice).ok_or_else(|| format!("the package has no {name}"))
    }

    pub fn text(&self, name: &str) -> Result<&str> {
        std::str::from_utf8(self.file(name)?).map_err(|_| format!("{name} is not text"))
    }
}

/// Makes a package. The same files always give the same bytes.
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

/// Packs all files of a folder.
pub fn pack_folder(folder: &Path) -> Result<(Package, Vec<u8>)> {
    let mut files = BTreeMap::new();
    collect(folder, "", &mut files).map_err(|error| format!("{}: {error}", folder.display()))?;
    pack(&files)
}

fn collect(
    folder: &Path,
    before: &str,
    files: &mut BTreeMap<String, Vec<u8>>,
) -> std::io::Result<()> {
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let name = format!("{before}{}", entry.file_name().to_string_lossy());
        if entry.file_type()?.is_dir() {
            collect(&entry.path(), &format!("{name}/"), files)?;
        } else {
            files.insert(name, fs::read(entry.path())?);
        }
    }
    Ok(())
}

/// The name of the file with a package.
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

/// Reads a SHA-256 that is written as in [`hex`].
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
        return Err("the content of the package is too large".into());
    }
    if !reader.into_inner().into_inner().is_empty() {
        return Err("the package has something after its end".into());
    }
    Ok(content)
}

fn check_name(name: &str) -> Result<()> {
    let is_plain = |c: char| c.is_ascii_alphanumeric() || ['.', '-', '_'].contains(&c);
    let is_part = |part: &str| !["", ".", ".."].contains(&part) && part.chars().all(is_plain);
    if name.len() <= LONGEST_PATH && name.split('/').all(is_part) {
        return Ok(());
    }
    Err(format!("the package has a file with the name {name:?}"))
}

#[expect(clippy::needless_pass_by_value, reason = "it is the function of a map_err")]
fn damaged(error: std::io::Error) -> String {
    format!("the package is damaged: {error}")
}
