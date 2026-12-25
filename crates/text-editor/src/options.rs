use std::path::PathBuf;
use std::process::Command;
use std::{env, io};

pub const USAGE: &str =
    "text-editor [--host FILE] [--telegram FILE] [--plugin FILE] [--no-format] [PATH]";

/// What the user wrote after the name of the program.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Options {
    /// The host program. Without one, it is the program beside this one.
    pub host: Option<PathBuf>,
    /// The program for Telegram. Without one, it is the program beside this one.
    pub telegram: Option<PathBuf>,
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
                "--host" => options.host = Some(value()?.into()),
                "--telegram" => options.telegram = Some(value()?.into()),
                "--plugin" => options.plugin = Some(value()?.into()),
                "--no-format" => options.no_format = true,
                _ if word.starts_with("--") => return Err(format!("{word} is not an option")),
                _ if options.path.is_some() => return Err("give one path".into()),
                _ => options.path = Some(word),
            }
        }
        Ok(options)
    }

    /// What the first screen shows. Without a path, it is the folder where the editor starts.
    pub fn first(&self) -> &str {
        self.path.as_deref().unwrap_or(".")
    }

    /// The command that starts the host.
    pub fn host_command(self) -> io::Result<Command> {
        Ok(Command::new(self.host.map_or_else(|| beside("text-editor-host"), Ok)?))
    }

    /// The program for Telegram, which the user also starts in a terminal for a sign-in.
    pub fn telegram_program(&self) -> io::Result<PathBuf> {
        self.telegram.clone().map_or_else(|| beside("text-editor-telegram"), Ok)
    }
}

/// The path of a program in the folder of this one.
fn beside(name: &str) -> io::Result<PathBuf> {
    Ok(env::current_exe()?.with_file_name(format!("{name}{}", env::consts::EXE_SUFFIX)))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    fn read(line: &str) -> Result<Options, String> {
        Options::read(line.split_whitespace().map(str::to_owned))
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
        assert_eq!(read("--fast").unwrap_err(), "--fast is not an option");
        assert_eq!(read("a b").unwrap_err(), "give one path");
    }

    #[test]
    fn the_host_is_the_program_beside_this_one_unless_another_is_named() {
        let program = |line| read(line).unwrap().host_command().unwrap().get_program().to_owned();
        assert_eq!(program("--host other/host"), "other/host");
        let name = if cfg!(windows) { "text-editor-host.exe" } else { "text-editor-host" };
        assert_eq!(program("a.rs"), env::current_exe().unwrap().with_file_name(name));
        let telegram = |line| read(line).unwrap().telegram_program().unwrap();
        assert_eq!(telegram("--telegram other/telegram"), Path::new("other/telegram"));
        let name = name.replace("host", "telegram");
        assert_eq!(telegram("a.rs"), env::current_exe().unwrap().with_file_name(name));
    }
}
