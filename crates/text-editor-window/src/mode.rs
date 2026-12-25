use std::fmt;

/// The line below a pane, which tells what the pane shows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModeLine {
    /// The encoding, the line ends and the state, such as `U:**-`.
    pub signs: String,
    pub name: String,
    /// The part of the text that is on the screen.
    pub part: String,
    /// The line and the column of the cursor, both counted from one.
    pub place: Option<(usize, usize)>,
    pub branch: Option<String>,
    pub language: String,
    pub errors: usize,
    /// The number of chats with new messages.
    pub chats: usize,
    /// The keys go to this pane.
    pub is_active: bool,
}

impl ModeLine {
    /// The words after the name.
    pub fn details(&self) -> String {
        let mut words = vec![self.part.clone()];
        words.extend(self.place.map(|(line, column)| format!("({line},{column})")));
        words.extend(self.branch.as_ref().map(|branch| format!("Git:{branch}")));
        words.push(format!("({})", self.language));
        words.extend((self.chats > 0).then(|| format!("Telegram:{}", self.chats)));
        words.join("  ")
    }

    /// The number of errors, if there are any.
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

/// The signs of Emacs for a text in UTF-8.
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

/// Which part of a text the lines from `top` on are, when `rows` of `lines` fit. The share is what
/// is above them.
pub fn part(top: usize, rows: usize, lines: usize) -> String {
    match (top == 0, top + rows >= lines) {
        (true, true) => "All".into(),
        (true, false) => "Top".into(),
        (false, true) => "Bot".into(),
        (false, false) => format!("{}%", (top * 100 / lines).max(1)),
    }
}
