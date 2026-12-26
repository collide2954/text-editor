use std::fs;
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};

use text_editor_plugin::hex;
use text_editor_protocol::PluginVersion;

use crate::writing::write_whole;

/// The programs that the user has allowed each plugin to run, the rights of its code, and the folders
/// that it can read. The file has one plugin and one program, right or folder on each line. A plugin is
/// given by its [`holder`]. Each check reads the file again, so that a removed line takes effect at once.
#[derive(Debug)]
pub struct Allowed {
    file: PathBuf,
}

impl Allowed {
    pub fn new(folder: &Path) -> Self {
        Self { file: folder.join("allowed") }
    }

    pub fn has(&self, plugin: &str, program: &str) -> bool {
        let line = line(plugin, program);
        fs::read_to_string(&self.file).is_ok_and(|text| text.lines().any(|known| known == line))
    }

    pub fn add(&self, plugin: &str, program: &str) -> io::Result<()> {
        if self.has(plugin, program) {
            return Ok(());
        }
        append(&self.file, &line(plugin, program))
    }

    /// Removes what the user has allowed the holder. The ID of a plugin also stands for each package
    /// of it from another file.
    pub fn forget(&self, holder: &str) -> io::Result<()> {
        let Ok(text) = fs::read_to_string(&self.file) else { return Ok(()) };
        let is_own = |line: &str| {
            line.strip_prefix(holder).is_some_and(|rest| rest.starts_with([':', FROM_FILE]))
        };
        let kept: Vec<_> = text.lines().filter(|line| !is_own(line)).collect();
        if kept.len() == text.lines().count() {
            return Ok(());
        }
        let text: String = kept.into_iter().flat_map(|line| [line, "\n"]).collect();
        write_whole(&self.file, text.as_bytes()).map(drop)
    }

    /// Whether the user has allowed a right, by its name in `CodeFile::rights`.
    pub fn has_right(&self, plugin: &str, right: &str) -> bool {
        self.has(plugin, &named(right))
    }

    pub fn add_right(&self, plugin: &str, right: &str) -> io::Result<()> {
        self.add(plugin, &named(right))
    }

    /// Returns the folders that the plugin can read, with all folders in them.
    pub fn folders(&self, plugin: &str) -> Vec<PathBuf> {
        let start = line(plugin, FOLDER);
        let text = fs::read_to_string(&self.file).unwrap_or_default();
        let folders = text.lines().filter_map(|line| line.strip_prefix(&start)).map(PathBuf::from);
        // Every path starts with an empty one.
        folders.filter(|folder| folder.is_absolute()).collect()
    }

    /// Allows the plugin to read a folder, which is a full path without control characters.
    pub fn add_folder(&self, plugin: &str, folder: &str) -> io::Result<()> {
        self.add(plugin, &format!("{FOLDER}{folder}"))
    }
}

/// The start of the entry for a folder. The name of a program cannot have a colon.
const FOLDER: &str = "folder: ";

/// The character between the ID and the hash of a plugin that is not installed. No ID contains it.
const FROM_FILE: char = '@';

/// Returns the name that stands for a plugin in the list. An installed plugin has the same one in each
/// version. For a plugin from another file, the user allows only this exact package.
pub fn holder(plugin: &PluginVersion) -> String {
    let PluginVersion { id, sha256, file, .. } = plugin;
    if file.is_some() { format!("{id}{FROM_FILE}{}", hex(sha256)) } else { id.clone() }
}

/// Appends a line to a file, which can be missing. The user can edit the file, so the last line can
/// lack its line break.
pub fn append(file: &Path, line: &str) -> io::Result<()> {
    fs::create_dir_all(file.parent().ok_or(ErrorKind::InvalidInput)?)?;
    let is_open = fs::read(file).is_ok_and(|text| text.last().is_some_and(|last| *last != b'\n'));
    let mut file = fs::OpenOptions::new().create(true).append(true).open(file)?;
    writeln!(file, "{}{line}", if is_open { "\n" } else { "" })
}

/// Returns the entry for a right. The name of a program cannot have a colon.
fn named(right: &str) -> String {
    format!("right: {right}")
}

fn line(plugin: &str, program: &str) -> String {
    format!("{plugin}: {program}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_yes_stays_and_covers_one_program() {
        let folder = tempfile::tempdir().unwrap();
        let folder = folder.path().join("new");
        Allowed::new(&folder).add("Rust", "rust-analyzer").unwrap();
        let allowed = Allowed::new(&folder);
        assert!(allowed.has("Rust", "rust-analyzer"));
        assert!(!allowed.has("Rust", "sh") && !allowed.has("Other", "rust-analyzer"));
    }

    #[test]
    fn a_removed_plugin_loses_its_approvals_and_those_of_its_files() {
        let folder = tempfile::tempdir().unwrap();
        let allowed = Allowed::new(folder.path());
        allowed.forget("rust").unwrap();
        for (holder, program) in [
            ("rust", "a"),
            ("rust@01", "b"),
            ("rust@02", "c"),
            ("rust-doc", "d"),
            ("go", "rust: a"),
        ] {
            allowed.add(holder, program).unwrap();
        }
        allowed.forget("rust@01").unwrap();
        assert!(!allowed.has("rust@01", "b") && allowed.has("rust@02", "c"));
        assert!(allowed.has("rust", "a"));
        allowed.forget("rust").unwrap();
        assert!(!allowed.has("rust", "a") && !allowed.has("rust@02", "c"));
        assert!(allowed.has("rust-doc", "d") && allowed.has("go", "rust: a"));
    }

    #[test]
    fn a_right_is_not_a_program() {
        let folder = tempfile::tempdir().unwrap();
        let allowed = Allowed::new(folder.path());
        allowed.add("chat", "network").unwrap();
        assert!(!allowed.has_right("chat", "network"));
        allowed.add_right("chat", "network").unwrap();
        assert!(allowed.has_right("chat", "network"));
        assert!(!allowed.has_right("chat", ".md files"));
    }

    #[test]
    fn a_folder_belongs_to_one_plugin_until_its_line_is_gone() {
        let place = tempfile::tempdir().unwrap();
        let allowed = Allowed::new(place.path());
        assert_eq!(allowed.folders("papers"), [] as [PathBuf; 0]);
        let folders = ["one: two", "three"].map(|name| place.path().join(name));
        for folder in &folders {
            allowed.add_folder("papers", folder.to_str().unwrap()).unwrap();
        }
        allowed.add_folder("other", place.path().to_str().unwrap()).unwrap();
        allowed.add_right("papers", "network").unwrap();
        assert_eq!(allowed.folders("papers"), folders);
        assert_eq!(allowed.folders("paper"), [] as [PathBuf; 0]);

        let file = place.path().join("allowed");
        let text = fs::read_to_string(&file).unwrap();
        let kept: Vec<_> = text.lines().filter(|line| !line.ends_with("three")).collect();
        fs::write(&file, kept.join("\n") + "\npapers: folder: \npapers: folder: a\n").unwrap();
        assert_eq!(allowed.folders("papers"), folders[..1]);
        allowed.forget("papers").unwrap();
        assert_eq!(allowed.folders("papers"), [] as [PathBuf; 0]);
        assert_eq!(allowed.folders("other"), [place.path()]);
    }
}
