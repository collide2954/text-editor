use std::fmt;

use serde::{Deserialize, Serialize};

/// The largest gap in a mode line.
const WIDEST: u8 = 24;
const HIGHEST: u8 = 40;
/// The space above and below the text, together.
const LEAST_SPACE: u8 = 8;
/// The most characters in a string of the file.
const LONGEST: usize = 60;

/// The mode line file of a plugin. It contains only data, and the editor draws it.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModeLineFile {
    /// The description in the prompt of `select-mode-line`.
    pub about: String,
    /// The groups of fields at the left end, in the middle and at the right end.
    pub left: Vec<Vec<ModeItem>>,
    #[serde(default)]
    pub center: Vec<Vec<ModeItem>>,
    pub right: Vec<Vec<ModeItem>>,
    /// The fields that disappear in a narrow window, in this order. The folder gets shorter first, and
    /// the name only gets shorter.
    #[serde(default)]
    pub narrow: Vec<ModeField>,
    pub space: ModeSpace,
    pub bar: ModeBar,
}

/// The sizes in a mode line, in logical pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModeSpace {
    pub height: u8,
    /// Size of the font.
    pub text: u8,
    /// Space between two groups.
    pub gap: u8,
    /// Space between two fields of a group.
    pub near: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModeBar {
    /// The background in the pane with the keyboard focus, and in the other one.
    pub active: ModeFill,
    pub idle: ModeFill,
    /// Whether a line separates the bar from the text above it.
    #[serde(default)]
    pub top: bool,
    /// Whether the bar has the shape of the current line, with the space of the theme around it.
    #[serde(default)]
    pub inset: bool,
    /// Whether a line separates the groups.
    #[serde(default)]
    pub lines: bool,
}

/// A background, whose color comes from the theme.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ModeFill {
    Page,
    Bar,
    IdleBar,
}

/// A field with its look. A field without a value takes no space.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModeItem {
    pub field: ModeField,
    /// The text around the value, such as `{} errors`.
    pub text: Option<String>,
    /// The text for the number 1, such as `1 error`.
    pub one: Option<String>,
    #[serde(default)]
    pub tone: ModeTone,
    #[serde(default)]
    pub bold: bool,
}

/// The color of a field, which comes from the theme.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ModeTone {
    #[default]
    Text,
    Quiet,
    Accent,
    Error,
    Warning,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ModeField {
    /// Whether the file has unsaved changes.
    Changed,
    /// Whether the file cannot be written.
    ReadOnly,
    Name,
    /// The folder of the file, with `~` for the home folder.
    Folder,
    /// The line and the column of the cursor.
    Place,
    /// The scroll position, such as `Top` or `40%`.
    Part,
    Branch,
    Language,
    /// The numbers of errors and of warnings in the file.
    Errors,
    Warnings,
    /// The language servers that are not ready, each with its state.
    Servers,
    /// The numbers of the plugins, such as that of the chats with new messages.
    Counts,
    /// Whether the lines end as on Windows.
    LineEnds,
    /// The help for the keys of the pane.
    Keys,
    /// The texts of the plugins about the file, such as `2 outdated`.
    Notes,
    /// The editing mode of a plugin with other keys, such as `<N>`.
    Editing,
}

/// The place of the value in the string of a field.
enum Form {
    /// `{}`
    Value,
    /// `{line}` and `{column}`
    Place,
    /// The field lacks a value, and the string itself is visible.
    Flag,
    /// The editor writes the text, because the field can have several values.
    Own,
}

/// Writes the name as in the file.
impl fmt::Display for ModeField {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.serialize(f)
    }
}

impl ModeField {
    const fn form(self) -> Form {
        match self {
            Self::Changed | Self::ReadOnly | Self::LineEnds => Form::Flag,
            Self::Place => Form::Place,
            Self::Servers | Self::Counts | Self::Notes => Form::Own,
            Self::Name
            | Self::Folder
            | Self::Part
            | Self::Branch
            | Self::Language
            | Self::Errors
            | Self::Warnings
            | Self::Keys
            | Self::Editing => Form::Value,
        }
    }

    const fn is_number(self) -> bool {
        matches!(self, Self::Errors | Self::Warnings)
    }
}

/// Whether a string is short and does not contain a line break or another control character.
fn is_line(text: &str) -> bool {
    text.chars().count() <= LONGEST && !text.contains(char::is_control)
}

impl ModeItem {
    fn check(&self) -> Result<(), String> {
        let Self { field, text, one, .. } = self;
        let wrong = |what: &str| Err(format!("the field {field} {what}"));
        let mut texts = text.iter().chain(one);
        if !texts.all(|text| is_line(text)) {
            return wrong(&format!("needs a string of one line with at most {LONGEST} characters"));
        }
        if one.is_some() && !field.is_number() {
            return wrong("has a string for the number 1, but lacks a number");
        }
        let has = |part: &str| text.as_ref().is_none_or(|text| text.contains(part));
        match field.form() {
            Form::Value if !has("{}") => wrong("needs {} in `text`"),
            Form::Place if !has("{line}") || !has("{column}") => {
                wrong("needs {line} and {column} in `text`")
            }
            Form::Flag if text.as_ref().is_none_or(|text| text.trim().is_empty()) => {
                wrong("needs a string in `text`")
            }
            Form::Own if text.is_some() => wrong("does not accept `text`"),
            _ => Ok(()),
        }
    }
}

impl ModeLineFile {
    pub fn read(text: &str) -> Result<Self, String> {
        let file: Self = toml::from_str(text).map_err(|error| error.message().to_owned())?;
        if file.about.trim().is_empty() || !is_line(&file.about) {
            return Err(format!("`about` needs one line with at most {LONGEST} characters"));
        }
        let ModeSpace { height, text, gap, near } = file.space;
        if height > HIGHEST || u16::from(text) + u16::from(LEAST_SPACE) > u16::from(height) {
            return Err(format!(
                "a mode line must be {LEAST_SPACE} higher than its text, and at most {HIGHEST} high"
            ));
        }
        if text < 10 || near > gap || gap > WIDEST {
            return Err(format!(
                "the text of a mode line must be at least 10 high, and near <= gap <= {WIDEST}"
            ));
        }
        let items = [&file.left, &file.center, &file.right];
        let mut fields = Vec::new();
        for item in items.into_iter().flatten().flatten() {
            item.check()?;
            if fields.contains(&item.field) {
                return Err(format!("the field {} is there twice", item.field));
            }
            fields.push(item.field);
        }
        if !fields.contains(&ModeField::Name) {
            return Err("the name must always be visible".into());
        }
        Ok(file)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = r#"
        about = "A bar for a test"
        left = [
            [{ field = "changed", text = "*" }, { field = "name", bold = true }],
            [{ field = "errors", text = "{} errors", one = "1 error", tone = "error" }],
        ]
        right = [[{ field = "place", text = "{line}, {column}" }], [{ field = "language" }]]
        narrow = ["language"]
        space = { height = 24, text = 12, gap = 18, near = 6 }
        bar = { active = "bar", idle = "idle-bar" }
    "#;

    /// Returns the error of the file with a change.
    fn error(from: &str, to: &str) -> String {
        let text = FILE.replacen(from, to, 1);
        assert_ne!(text, FILE);
        ModeLineFile::read(&text).unwrap_err()
    }

    #[test]
    fn a_mode_line_is_read() {
        let file = ModeLineFile::read(FILE).unwrap();
        let fields = |groups: &[Vec<ModeItem>]| {
            groups.iter().flatten().map(|item| item.field).collect::<Vec<_>>()
        };
        assert_eq!(fields(&file.left), [ModeField::Changed, ModeField::Name, ModeField::Errors]);
        assert_eq!(fields(&file.right), [ModeField::Place, ModeField::Language]);
        assert_eq!((file.left[0].len(), file.left[0][1].tone), (2, ModeTone::Text));
        assert_eq!(file.left[1][0].tone, ModeTone::Error);
    }

    #[test]
    fn a_name_that_the_editor_does_not_know_is_an_error() {
        assert!(error("\"language\" }", "\"weather\" }").contains("unknown variant `weather`"));
        assert!(error("\"error\" }", "\"#ff0000\" }").contains("unknown variant `#ff0000`"));
        assert!(error("bold", "italic").contains("unknown field `italic`"));
        assert!(error("space =", "size =").contains("unknown field `size`"));
    }

    #[test]
    fn the_description_is_one_line() {
        for about in ["", "\\n", "a\\nb", &"a".repeat(61)] {
            let error = error("A bar for a test", about);
            assert_eq!(error, "`about` needs one line with at most 60 characters");
        }
    }

    #[test]
    fn the_name_is_always_visible() {
        let always = "the name must always be visible";
        assert_eq!(error(", { field = \"name\", bold = true }", ""), always);
        let twice = error("{ field = \"language\" }", "{ field = \"name\" }");
        assert_eq!(twice, "the field name is there twice");
    }

    #[test]
    fn a_text_contains_the_value_of_its_field() {
        for (from, to) in [
            ("{} errors", "errors"),
            ("{line}, {column}", "{line}"),
            ("{line}, {column}", "{}"),
            (", text = \"*\"", ""),
            ("text = \"*\"", "text = \" \""),
            ("{ field = \"language\" }", "{ field = \"language\", one = \"x\" }"),
            ("{ field = \"language\" }", "{ field = \"servers\", text = \"{}\" }"),
            ("{} errors", "{} errors\\n"),
            ("{} errors", "{} errors and a string that is far too long for any bar in a window"),
        ] {
            assert!(error(from, to).starts_with("the field "), "{to}");
        }
        let read_only = error("\"changed\", text = \"*\"", "\"read-only\"");
        assert_eq!(read_only, "the field read-only needs a string in `text`");
    }

    #[test]
    fn the_sizes_leave_room_for_the_text() {
        for (height, text, gap, near) in [
            (41, 12, 18, 6),
            (19, 12, 18, 6),
            (24, 9, 18, 6),
            (24, 12, 25, 6),
            (24, 12, 5, 6),
            (24, 255, 0, 0),
        ] {
            let sizes = format!("height = {height}, text = {text}, gap = {gap}, near = {near}");
            let error = error("height = 24, text = 12, gap = 18, near = 6", &sizes);
            assert!(error.contains("mode line must be"), "{sizes}");
        }
        assert!(ModeLineFile::read(&FILE.replace("height = 24", "height = 20")).is_ok());
    }
}
