//! The buttons that the editor shows after lines of a file before the code of the plugin runs.

use regex::Regex;
use serde::de::Error;
use serde::{Deserialize, Deserializer};
use text_editor_interface::ButtonIcon;

use crate::code::{CodeCommand, CodeFile};
use crate::manifest::is_plain;

const MOST_BUTTONS: usize = 8;
const LONGEST_LABEL: usize = 16;
const LONGEST_PATTERN: usize = 200;

/// A button after the end of each line that matches a pattern, such as the first line of a cell. A click
/// moves the cursor there, and then runs the command as its keys do.
///
/// The running code can replace the button of a line, such as during the run of a cell.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LineButton {
    /// The extensions of the files with the button.
    pub files: Vec<String>,
    pub line: LinePattern,
    /// The name of a command of the plugin with `files = true`.
    pub command: String,
    pub label: String,
    pub icon: ButtonIcon,
}

/// A regular expression for one line. The time for a match is linear in the length of the line.
#[derive(Clone, Debug)]
pub struct LinePattern(Regex);

impl LinePattern {
    /// Whether a line without its line break matches.
    pub fn matches(&self, line: &str) -> bool {
        self.0.is_match(line)
    }
}

impl PartialEq for LinePattern {
    fn eq(&self, other: &Self) -> bool {
        self.0.as_str() == other.0.as_str()
    }
}

impl Eq for LinePattern {}

impl<'de> Deserialize<'de> for LinePattern {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let pattern = String::deserialize(deserializer)?;
        if pattern.len() > LONGEST_PATTERN {
            return Err(D::Error::custom("the pattern of a button is too long"));
        }
        let regex = Regex::new(&pattern);
        regex.map(Self).map_err(|_| D::Error::custom("the pattern of a button is not valid"))
    }
}

/// Returns an error message if the buttons of a manifest are not valid.
pub fn check(
    buttons: &[LineButton],
    code: Option<&CodeFile>,
    commands: &[CodeCommand],
) -> Result<(), String> {
    if buttons.len() > MOST_BUTTONS {
        return Err(format!("it has more than {MOST_BUTTONS} buttons"));
    }
    let known = code.map_or(&[][..], |code| &code.files);
    for LineButton { files, command, label, .. } in buttons {
        if !is_plain(label) || label.chars().count() > LONGEST_LABEL {
            return Err("the label of a button is empty, too long or has special characters".into());
        }
        if files.is_empty() || !files.iter().all(|extension| known.contains(extension)) {
            return Err(format!("the button {label} is for a file that the code cannot read"));
        }
        if !commands.iter().any(|own| own.name == *command && own.files) {
            return Err(format!("the button {label} needs a command for files"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use text_editor_interface::ButtonIcon;

    use crate::Manifest;

    const START: &str = "id = 'notes'
name = 'Notes'
version = '1.0.0'
interface = '1'
[code]
wasm = 'notes.wasm'
files = ['md', 'py']
[[command]]
name = 'notes-run'
help = 'Run the cell'
files = true
[[command]]
name = 'notes'
help = 'List the notes'
";
    const BUTTON: &str = "[[button]]
files = ['md']
line = '^```\\{python\\b'
command = 'notes-run'
label = 'Run'
icon = 'start'
";

    fn read(button: &str) -> Result<Manifest, String> {
        Manifest::read(&format!("{START}{button}"))
    }

    #[test]
    fn a_button_is_for_the_lines_that_match() {
        let manifest = read(BUTTON).unwrap();
        let [button] = &manifest.buttons[..] else { panic!("{manifest:?}") };
        assert_eq!((button.label.as_str(), button.icon), ("Run", ButtonIcon::Start));
        assert_eq!((&button.files[..], button.command.as_str()), (&["md".into()][..], "notes-run"));
        for (line, is_match) in
            [("```{python}", true), ("```{python, echo=false}", true), ("```{pythonic}", false)]
        {
            assert_eq!(button.line.matches(line), is_match, "{line}");
        }
        assert_eq!(read("").unwrap().buttons, []);
    }

    #[test]
    fn a_wrong_button_has_a_reason() {
        let error = |old: &str, new: &str| {
            assert!(BUTTON.contains(old));
            read(&BUTTON.replace(old, new)).unwrap_err()
        };
        let label = "the label of a button is empty, too long or has special characters";
        assert_eq!(error("'Run'", "''"), label);
        assert_eq!(error("'Run'", "'Run this and that'"), label);
        assert_eq!(error("'Run'", "\"Run\\u202e\""), label);
        let file = "the button Run is for a file that the code cannot read";
        assert_eq!(error("['md']", "[]"), file);
        assert_eq!(error("['md']", "['md', 'rs']"), file);
        for name in ["notes", "notes-stop", "quit"] {
            let error = error("'notes-run'", &format!("'{name}'"));
            assert_eq!(error, "the button Run needs a command for files");
        }
        assert!(error("\\b", "[").contains("the pattern of a button is not valid"));
        assert!(error("\\b", &"a".repeat(200)).contains("the pattern of a button is too long"));
        assert!(error("'start'", "'rocket'").contains("rocket"));
        assert_eq!(read(&BUTTON.repeat(9)).unwrap_err(), "it has more than 8 buttons");
    }
}
