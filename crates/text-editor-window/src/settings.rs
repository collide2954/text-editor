use std::fs::{self, File};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use toml::{Table, Value};

type Result<T> = std::result::Result<T, String>;

const FILE: &str = "settings.toml";

/// A part of the window that a plugin can draw, or its keys. The user selects one plugin for each.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LookPart {
    Theme,
    ModeLine,
    Keys,
}

impl LookPart {
    pub const ALL: [Self; 3] = [Self::Theme, Self::ModeLine, Self::Keys];

    /// Returns the name of the setting.
    const fn setting(self) -> &'static str {
        match self {
            Self::Theme => "theme",
            Self::ModeLine => "mode-line",
            Self::Keys => "keys",
        }
    }

    /// Returns the name in a message.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Theme => "theme",
            Self::ModeLine => "mode line",
            Self::Keys => "key table",
        }
    }
}

/// The settings file of the user. The editor changes only the lines of its own commands, so
/// comments and unknown settings stay.
#[derive(Clone, Debug)]
pub struct Settings {
    folder: PathBuf,
}

impl Settings {
    pub fn new(folder: &Path) -> Self {
        Self { folder: folder.to_owned() }
    }

    /// Returns the ID of the plugin that the user selected for a part of the window.
    pub fn plugin(&self, part: LookPart) -> Result<Option<String>> {
        let (_, table) = self.read()?;
        match table.get(part.setting()) {
            None => Ok(None),
            Some(Value::String(id)) => Ok(Some(id.clone())),
            Some(_) => {
                let name = part.name();
                Err(format!("{FILE}: the {name} must be the name of a plugin in quotes"))
            }
        }
    }

    /// Selects the plugin for a part of the window, or removes the setting.
    pub fn set_plugin(&self, part: LookPart, id: Option<&str>) -> Result<()> {
        let setting = part.setting();
        let explain = |error: std::io::Error| format!("{FILE} cannot be written: {error}");
        fs::create_dir_all(&self.folder).map_err(explain)?;
        // Another window can change the file at the same time.
        let lock = File::create(self.folder.join(".lock")).map_err(explain)?;
        lock.lock().map_err(explain)?;
        let (text, mut wanted) = self.read()?;
        let line = id.map(|id| format!("{setting} = {}\n", Value::from(id)));
        match id {
            Some(id) => drop(wanted.insert(setting.into(), id.into())),
            None => drop(wanted.remove(setting)),
        }
        let new = with_line(&text, setting, line.as_deref().unwrap_or_default());
        if toml::from_str::<Table>(&new).ok() != Some(wanted) {
            return Err(format!("{FILE} has a {setting} setting that the editor cannot replace"));
        }
        // A settings file can be a link into a repository with the settings of the user.
        let file = self.folder.join(FILE);
        let file = fs::canonicalize(&file).unwrap_or(file);
        let folder = file.parent().unwrap_or(&self.folder);
        let mut written =
            tempfile::Builder::new().prefix(".new-").tempfile_in(folder).map_err(explain)?;
        written.write_all(new.as_bytes()).map_err(explain)?;
        written.persist(file).map_err(|error| explain(error.error))?;
        Ok(())
    }

    fn read(&self) -> Result<(String, Table)> {
        let text = match fs::read_to_string(self.folder.join(FILE)) {
            Err(error) if error.kind() == ErrorKind::NotFound => String::new(),
            text => text.map_err(|error| format!("{FILE} cannot be read: {error}"))?,
        };
        let table = toml::from_str(&text)
            .map_err(|error| format!("{FILE} is not valid: {}", error.message()))?;
        Ok((text, table))
    }
}

/// Replaces the line of a setting before the first table, or adds it at the start of the file.
fn with_line(text: &str, name: &str, line: &str) -> String {
    let is_own = |own: &str| own.split_once('=').is_some_and(|(own, _)| own.trim() == name);
    let mut lines = text.split_inclusive('\n');
    let top = lines.clone().take_while(|line| !line.trim_start().starts_with('['));
    let Some(place) = top.into_iter().position(is_own) else { return format!("{line}{text}") };
    let before: String = lines.by_ref().take(place).collect();
    format!("{before}{line}{}", lines.skip(1).collect::<String>())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(text: &str) -> (tempfile::TempDir, Settings) {
        let folder = tempfile::tempdir().unwrap();
        fs::write(folder.path().join(FILE), text).unwrap();
        let settings = Settings::new(folder.path());
        (folder, settings)
    }

    fn text(folder: &tempfile::TempDir) -> String {
        fs::read_to_string(folder.path().join(FILE)).unwrap()
    }

    #[test]
    fn a_theme_is_kept_and_removed() {
        let folder = tempfile::tempdir().unwrap();
        let settings = Settings::new(&folder.path().join("new"));
        assert_eq!(settings.plugin(LookPart::Theme), Ok(None));
        settings.set_plugin(LookPart::Theme, Some("adwaita")).unwrap();
        assert_eq!(settings.plugin(LookPart::Theme), Ok(Some("adwaita".into())));
        settings.set_plugin(LookPart::Theme, None).unwrap();
        assert_eq!(settings.plugin(LookPart::Theme), Ok(None));
    }

    #[test]
    fn each_part_of_the_window_has_its_own_setting() {
        let (folder, settings) = with("theme = 'a'\n");
        settings.set_plugin(LookPart::ModeLine, Some("b")).unwrap();
        assert_eq!(text(&folder), "mode-line = \"b\"\ntheme = 'a'\n");
        assert_eq!(settings.plugin(LookPart::ModeLine), Ok(Some("b".into())));
        settings.set_plugin(LookPart::Theme, None).unwrap();
        assert_eq!(settings.plugin(LookPart::ModeLine), Ok(Some("b".into())));
        let (_folder, settings) = with("mode-line = true");
        let error = settings.plugin(LookPart::ModeLine).unwrap_err();
        assert_eq!(error, "settings.toml: the mode line must be the name of a plugin in quotes");
    }

    #[test]
    fn the_rest_of_the_file_stays() {
        let (folder, settings) =
            with("# mine\nfont = 1\n theme = 'a' # old\n\n[keys]\ntheme = 2\n");
        settings.set_plugin(LookPart::Theme, Some("b")).unwrap();
        assert_eq!(text(&folder), "# mine\nfont = 1\ntheme = \"b\"\n\n[keys]\ntheme = 2\n");
        settings.set_plugin(LookPart::Theme, None).unwrap();
        assert_eq!(text(&folder), "# mine\nfont = 1\n\n[keys]\ntheme = 2\n");
        settings.set_plugin(LookPart::Theme, Some("c")).unwrap();
        assert_eq!(text(&folder), "theme = \"c\"\n# mine\nfont = 1\n\n[keys]\ntheme = 2\n");
    }

    #[test]
    fn a_file_with_a_mistake_is_not_changed() {
        for wrong in [
            "theme = ",
            "theme = 'a'\ntheme = 'b'",
            "\"theme\" = 'a'\n",
            "a = '''\ntheme = 1\n'''\n",
        ] {
            let (folder, settings) = with(wrong);
            assert!(
                settings.set_plugin(LookPart::Theme, Some("b")).is_err()
                    || settings.plugin(LookPart::Theme) == Ok(Some("b".into())),
                "{wrong}"
            );
            if settings.plugin(LookPart::Theme) != Ok(Some("b".into())) {
                assert_eq!(text(&folder), wrong);
            }
        }
        let (_folder, settings) = with("theme = 1");
        assert!(settings.plugin(LookPart::Theme).unwrap_err().contains("in quotes"));
    }

    #[cfg(unix)]
    #[test]
    fn a_link_to_the_file_stays_a_link() {
        let (target, _) = with("a = 1\n");
        let folder = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(target.path().join(FILE), folder.path().join(FILE)).unwrap();
        Settings::new(folder.path()).set_plugin(LookPart::Theme, Some("b")).unwrap();
        assert_eq!(text(&target), "theme = \"b\"\na = 1\n");
        assert!(folder.path().join(FILE).is_symlink());
    }
}
