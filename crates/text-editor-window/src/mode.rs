use std::fmt;

use text_editor_protocol::{ServerState, Service};

use crate::path;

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
    /// The texts of the plugins about the file, such as `2 outdated`.
    pub notes: Vec<String>,
    pub errors: usize,
    pub servers: Vec<ServerMark>,
    /// The numbers of the plugins, such as that of the chats with new messages, after their names.
    pub counts: Vec<(String, u32)>,
    /// Whether the pane has the keyboard focus.
    pub is_active: bool,
}

/// A language server in the mode line, such as `[rust-analyzer: loading]`. A server that is ready
/// is shown without a state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerMark {
    pub text: String,
    pub is_off: bool,
}

impl ServerMark {
    /// Creates the mark for the server of a file. `state` is `None` if the service is not a server,
    /// or if the host has ended.
    pub fn new(program: &str, service: Service, state: Option<ServerState>) -> Self {
        let (word, is_off) = match (service, state) {
            (Service::NotAllowed, _) => ("not allowed", true),
            (Service::NotTrusted, _) => ("not trusted", true),
            (Service::Off, _) | (Service::Server(_), None | Some(ServerState::Ended)) => {
                ("not running", true)
            }
            (Service::Server(_), Some(ServerState::Starting)) => ("starting", false),
            (Service::Server(_), Some(ServerState::Loading)) => ("loading", false),
            (Service::Server(_), Some(ServerState::Ready)) => ("", false),
        };
        let program = path::name(program);
        let text =
            if word.is_empty() { format!("[{program}]") } else { format!("[{program}: {word}]") };
        Self { text, is_off }
    }
}

impl ModeLine {
    /// Returns the fields between the name and the number of errors.
    pub fn details(&self) -> String {
        let mut words = vec![self.part.clone()];
        words.extend(self.place.map(|(line, column)| format!("({line},{column})")));
        words.extend(self.branch.as_ref().map(|branch| format!("Git:{branch}")));
        words.push(format!("({})", self.language));
        words.extend(self.notes.iter().cloned());
        words.extend(self.counts.iter().map(|(name, count)| format!("{name}:{count}")));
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
        self.errors().map_or(Ok(()), |errors| write!(f, "  {errors}"))?;
        self.servers.iter().try_for_each(|server| write!(f, "  {}", server.text))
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
