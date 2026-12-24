use std::path::PathBuf;
use std::process::Command;
use std::{env, fs, io};

use text_editor_window::{install, start_command};

pub const USAGE: &str =
    "text-editor [--wsl DISTRIBUTION] [--host FILE] [--plugin FILE] [--no-format] [PATH]";

/// What the user wrote after the name of the program.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Options {
    /// The WSL distribution with the files, or this computer.
    pub wsl: Option<String>,
    /// The host program. Without one, it is the program beside this one.
    pub host: Option<PathBuf>,
    /// The package of a plugin that takes the place of the installed one for this session.
    pub plugin: Option<PathBuf>,
    /// Saves files without the usual form of their language.
    pub no_format: bool,
    pub path: Option<String>,
}

impl Options {
    pub fn read(words: impl IntoIterator<Item = String>) -> Result<Self, String> {
        let mut options = Self::default();
        let mut words = words.into_iter();
        while let Some(word) = words.next() {
            let mut value = || words.next().ok_or_else(|| format!("{word} needs a value"));
            match word.as_str() {
                "--wsl" => options.wsl = Some(value()?),
                "--host" => options.host = Some(value()?.into()),
                "--plugin" => options.plugin = Some(value()?.into()),
                "--no-format" => options.no_format = true,
                _ if word.starts_with("--") => return Err(format!("{word} is not an option")),
                _ if options.path.is_some() => return Err("give one path".into()),
                _ => options.path = Some(word),
            }
        }
        Ok(options)
    }

    /// The command that starts the host. A host for WSL is copied there first.
    pub fn host_command(self) -> io::Result<Command> {
        let beside =
            |name: String| -> io::Result<PathBuf> { Ok(env::current_exe()?.with_file_name(name)) };
        let Some(distribution) = self.wsl else {
            let name = format!("text-editor-host{}", env::consts::EXE_SUFFIX);
            return Ok(Command::new(self.host.map_or_else(|| beside(name), Ok)?));
        };
        let file = self.host.map_or_else(|| beside("text-editor-host-linux".into()), Ok)?;
        let program = fs::read(&file).map_err(|error| {
            io::Error::new(error.kind(), format!("{}: {error}", file.display()))
        })?;
        let shell = || {
            let mut shell = Command::new("wsl.exe");
            shell.args(["-d", &distribution, "--cd", "~", "--exec", "sh", "-c"]);
            shell
        };
        install(shell, &program)?;
        Ok(start_command(shell(), &program))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(line: &str) -> Result<Options, String> {
        Options::read(line.split_whitespace().map(str::to_owned))
    }

    #[test]
    fn a_distribution_and_a_path_are_read() {
        let options = read("--wsl Fedora --plugin a.tar.gz --no-format src/main.rs").unwrap();
        assert_eq!(options.wsl.as_deref(), Some("Fedora"));
        assert_eq!(options.plugin.as_deref(), Some(std::path::Path::new("a.tar.gz")));
        assert!(options.no_format);
        assert_eq!(options.path.as_deref(), Some("src/main.rs"));
    }

    #[test]
    fn a_wrong_word_is_named() {
        assert_eq!(read("--wsl").unwrap_err(), "--wsl needs a value");
        assert_eq!(read("--fast").unwrap_err(), "--fast is not an option");
        assert_eq!(read("a b").unwrap_err(), "give one path");
    }
}
