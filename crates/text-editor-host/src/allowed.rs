use std::fs;
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};

use text_editor_plugin::Right;

/// The programs that the user has allowed each plugin to run, and the rights of its code. The file has
/// one plugin and one program or right on each line.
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

    pub fn has_right(&self, plugin: &str, right: Right) -> bool {
        self.has(plugin, &named(right))
    }

    pub fn add_right(&self, plugin: &str, right: Right) -> io::Result<()> {
        self.add(plugin, &named(right))
    }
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
fn named(right: Right) -> String {
    format!("right: {}", right.name())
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
    fn a_right_is_not_a_program() {
        let folder = tempfile::tempdir().unwrap();
        let allowed = Allowed::new(folder.path());
        allowed.add("chat", "network").unwrap();
        assert!(!allowed.has_right("chat", Right::Network));
        allowed.add_right("chat", Right::Network).unwrap();
        assert!(allowed.has_right("chat", Right::Network));
        assert!(!allowed.has_right("chat", Right::Sound));
    }
}
