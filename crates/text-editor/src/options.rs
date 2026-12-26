use std::ffi::OsString;
use std::path::PathBuf;
use std::process::Command;
use std::{env, io};

pub const USAGE: &str = "text-editor [--host FILE] [--plugin FILE] [--no-format] [PATH]";

/// The command-line arguments.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Options {
    /// Path of the host executable. The default is `text-editor-host` in the folder of this
    /// executable.
    pub host: Option<PathBuf>,
    /// Path of a plugin package that replaces the installed plugin for this session.
    pub plugin: Option<PathBuf>,
    /// Whether to save files without formatting them.
    pub no_format: bool,
    pub path: Option<String>,
}

impl Options {
    pub fn read(words: impl IntoIterator<Item = OsString>) -> Result<Self, String> {
        let text = |word: OsString| {
            word.into_string().map_err(|word| format!("{} is not UTF-8 text", word.display()))
        };
        let mut options = Self::default();
        let mut words = words.into_iter().map(text);
        while let Some(word) = words.next() {
            let word = word?;
            let mut value = || words.next().unwrap_or_else(|| Err(format!("{word} needs a value")));
            match word.as_str() {
                "--host" => options.host = Some(value()?.into()),
                "--plugin" => options.plugin = Some(value()?.into()),
                "--no-format" => options.no_format = true,
                _ if word.starts_with("--") => return Err(format!("Unknown option {word}")),
                _ if options.path.is_some() => return Err("Only one path is allowed".into()),
                _ => options.path = Some(word),
            }
        }
        Ok(options)
    }

    /// Returns the path to open at the start. The default is the current folder.
    pub fn first(&self) -> &str {
        self.path.as_deref().unwrap_or(".")
    }

    /// Returns the command that starts the host process.
    pub fn host_command(self) -> io::Result<Command> {
        let beside = || -> io::Result<PathBuf> {
            let name = format!("text-editor-host{}", env::consts::EXE_SUFFIX);
            Ok(env::current_exe()?.with_file_name(name))
        };
        Ok(Command::new(self.host.map_or_else(beside, Ok)?))
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    fn read(line: &str) -> Result<Options, String> {
        Options::read(line.split_whitespace().map(OsString::from))
    }

    #[test]
    fn the_options_and_a_path_are_read() {
        let options = read("--host a --plugin b.tar.gz --no-format src/main.rs").unwrap();
        assert_eq!(options.host.as_deref(), Some(Path::new("a")));
        assert_eq!(options.plugin.as_deref(), Some(Path::new("b.tar.gz")));
        assert!(options.no_format);
        assert_eq!(options.path.as_deref(), Some("src/main.rs"));
    }

    #[test]
    fn the_first_screen_is_the_path_or_the_folder_of_the_start() {
        assert_eq!(read("--no-format a.rs").unwrap().first(), "a.rs");
        assert_eq!(read("--no-format").unwrap().first(), ".");
    }

    #[test]
    fn a_wrong_word_is_named() {
        assert_eq!(read("--host").unwrap_err(), "--host needs a value");
        assert_eq!(read("--fast").unwrap_err(), "Unknown option --fast");
        assert_eq!(read("a b").unwrap_err(), "Only one path is allowed");
    }

    #[cfg(unix)]
    #[test]
    fn a_path_that_is_no_text_is_named() {
        use std::os::unix::ffi::OsStringExt;
        let path = OsString::from_vec(b"a\xff.txt".to_vec());
        assert_eq!(Options::read([path]).unwrap_err(), "a\u{fffd}.txt is not UTF-8 text");
    }

    #[test]
    fn the_host_is_the_program_beside_this_one_unless_another_is_named() {
        let program = |line| read(line).unwrap().host_command().unwrap().get_program().to_owned();
        assert_eq!(program("--host other/host"), "other/host");
        let name = if cfg!(windows) { "text-editor-host.exe" } else { "text-editor-host" };
        assert_eq!(program("a.rs"), env::current_exe().unwrap().with_file_name(name));
    }
}
