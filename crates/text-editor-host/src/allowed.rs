use std::fs;
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};

/// The programs that the user has allowed each plugin to run. The file has one plugin and one
/// program on each line.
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
        fs::create_dir_all(self.file.parent().ok_or(ErrorKind::InvalidInput)?)?;
        let mut file = fs::OpenOptions::new().create(true).append(true).open(&self.file)?;
        writeln!(file, "{}", line(plugin, program))
    }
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
}
