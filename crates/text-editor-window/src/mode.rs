use std::fmt;

/// The mode line below a pane, which shows the state of its buffer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModeLine {
    /// The encoding, the line endings, and the read-only and modified flags, such as `U:**-`.
    pub signs: String,
    pub name: String,
    /// The scroll position, such as `Top` or `40%`.
    pub part: String,
    /// The line and the column of the cursor, both counted from 1.
    pub place: Option<(usize, usize)>,
    pub branch: Option<String>,
    pub language: String,
    pub errors: usize,
    /// Whether the pane has the keyboard focus.
    pub is_active: bool,
}

impl ModeLine {
    /// Returns the fields between the name and the number of errors.
    pub fn details(&self) -> String {
        let mut words = vec![self.part.clone()];
        words.extend(self.place.map(|(line, column)| format!("({line},{column})")));
        words.extend(self.branch.as_ref().map(|branch| format!("Git:{branch}")));
        words.push(format!("({})", self.language));
        words.join("  ")
    }

    /// Returns the number of errors as text, or `None` without errors.
    pub fn errors(&self) -> Option<String> {
        match self.errors {
            0 => None,
            1 => Some("1 error".into()),
            count => Some(format!("{count} errors")),
        }
    }
}

impl fmt::Display for ModeLine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}  {}  {}", self.signs, self.name, self.details())?;
        self.errors().map_or(Ok(()), |errors| write!(f, "  {errors}"))
    }
}

/// Returns the first field of the mode line, in the format of Emacs for UTF-8.
pub fn signs(has_windows_line_ends: bool, is_read_only: bool, is_modified: bool) -> String {
    let ends = if has_windows_line_ends { "(DOS)" } else { ":" };
    let state = match (is_read_only, is_modified) {
        (true, true) => "%*",
        (true, false) => "%%",
        (false, true) => "**",
        (false, false) => "--",
    };
    format!("U{ends}{state}-")
}

/// Returns the scroll position of a view that starts at the line `top` and shows `rows` of `lines`
/// lines. The percentage is the share of the lines above the view.
pub fn part(top: usize, rows: usize, lines: usize) -> String {
    match (top == 0, top + rows >= lines) {
        (true, true) => "All".into(),
        (true, false) => "Top".into(),
        (false, true) => "Bot".into(),
        (false, false) => format!("{}%", (top * 100 / lines).max(1)),
    }
}
