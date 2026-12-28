use std::fmt;

use text_editor_plugin::{ModeField, ModeItem, ModeTone};
use text_editor_protocol::{ServerState, Service};

use crate::path;

/// The mode line below a pane, which shows the state of its buffer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModeLine {
    /// The encoding, the line endings, and the read-only and modified flags, such as `U:**-`.
    pub signs: String,
    pub name: String,
    /// The folder of the file. It is empty for a buffer without a file.
    pub folder: String,
    pub state: FileState,
    /// The mode of the key table, such as `<N>`, or `None` with the usual keys.
    pub editing: Option<String>,
    /// The scroll position, such as `Top` or `40%`.
    pub part: String,
    /// The line and the column of the cursor, both counted from 1.
    pub place: Option<(usize, usize)>,
    pub branch: Option<String>,
    pub language: String,
    /// The texts of the plugins about the file, such as `2 outdated`.
    pub notes: Vec<String>,
    pub errors: usize,
    pub warnings: usize,
    pub servers: Vec<ServerMark>,
    /// The numbers of the plugins, such as that of the chats with new messages, after their names.
    pub counts: Vec<(String, u32)>,
    /// Whether the pane has the keyboard focus.
    pub is_active: bool,
}

/// The state of a file, which the first field of the mode line of Emacs also contains.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FileState {
    /// Whether the file has unsaved changes, or the listing has new names.
    pub is_changed: bool,
    /// Whether the file on disk cannot be written.
    pub is_read_only: bool,
    pub has_windows_line_ends: bool,
}

/// A language server in the mode line. The one of Emacs shows it as `[rust-analyzer: loading]`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerMark {
    pub program: String,
    /// The state, such as `loading`, or `None` if the server is ready.
    pub state: Option<&'static str>,
    pub is_off: bool,
}

impl ServerMark {
    /// Creates the mark for the server of a file. `state` is `None` if the service is not a server,
    /// or if the host has ended.
    pub fn new(program: &str, service: Service, state: Option<ServerState>) -> Self {
        let (state, is_off) = match (service, state) {
            (Service::NotAllowed, _) => (Some("not allowed"), true),
            (Service::NotTrusted, _) => (Some("not trusted"), true),
            (Service::Off, _) | (Service::Server(_), None | Some(ServerState::Ended)) => {
                (Some("not running"), true)
            }
            (Service::Server(_), Some(ServerState::Starting)) => (Some("starting"), false),
            (Service::Server(_), Some(ServerState::Loading)) => (Some("loading"), false),
            (Service::Server(_), Some(ServerState::Ready)) => (None, false),
        };
        Self { program: path::name(program).into(), state, is_off }
    }
}

/// Writes the server as in the mode line of Emacs.
impl fmt::Display for ServerMark {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self { program, state, .. } = self;
        match state {
            Some(state) => write!(f, "[{program}: {state}]"),
            None => write!(f, "[{program}]"),
        }
    }
}

/// A field in the mode line of Emacs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Field {
    pub field: ModeField,
    pub text: String,
    /// The server of this field, or `None` for all other fields.
    pub server: Option<ServerMark>,
}

impl ModeLine {
    /// Returns the fields of the mode line of Emacs in their order. `ModeField::Changed` has all
    /// signs.
    pub fn fields(&self) -> Vec<Field> {
        let errors = match self.errors {
            0 => String::new(),
            1 => "1 error".into(),
            count => format!("{count} errors"),
        };
        let place = self.place.map(|(line, column)| format!("({line},{column})"));
        let branch = self.branch.as_ref().map(|branch| format!("Git:{branch}"));
        let mut fields = vec![
            (ModeField::Changed, self.signs.clone()),
            (ModeField::Name, self.name.clone()),
            (ModeField::Part, self.part.clone()),
            (ModeField::Place, place.unwrap_or_default()),
            (ModeField::Editing, self.editing.clone().unwrap_or_default()),
            (ModeField::Branch, branch.unwrap_or_default()),
            (ModeField::Language, format!("({})", self.language)),
        ];
        fields.extend(self.notes.iter().map(|note| (ModeField::Notes, note.clone())));
        let counts = self.counts.iter().map(|(name, count)| format!("{name}:{count}"));
        fields.extend(counts.map(|count| (ModeField::Counts, count)));
        fields.push((ModeField::Errors, errors));
        let servers = self.servers.iter().map(|server| Field {
            field: ModeField::Servers,
            text: server.to_string(),
            server: Some(server.clone()),
        });
        let fields = fields.into_iter().filter(|(_, text)| !text.is_empty());
        fields.map(|(field, text)| Field { field, text, server: None }).chain(servers).collect()
    }

    /// Returns the strings of a field in the mode line of a plugin, each with its tone. `keys` is the
    /// help for the keys of the pane. The list is empty for a field without a value.
    pub fn field(&self, item: &ModeItem, keys: &str) -> Vec<(String, ModeTone)> {
        let flag = |is_set: bool| is_set.then(String::new);
        let some = |text: &str| (!text.is_empty()).then(|| text.to_owned());
        let count = |count: usize| (count > 0).then(|| count.to_string());
        let value = match item.field {
            ModeField::Changed => flag(self.state.is_changed),
            ModeField::ReadOnly => flag(self.state.is_read_only),
            ModeField::LineEnds => flag(self.state.has_windows_line_ends),
            ModeField::Name => some(&self.name),
            ModeField::Folder => some(&self.folder),
            ModeField::Part => some(&self.part),
            ModeField::Branch => self.branch.clone(),
            // The name `*terminal*` already says that this is a terminal.
            ModeField::Language => some(&self.language)
                .filter(|language| !self.name.trim_matches('*').eq_ignore_ascii_case(language)),
            ModeField::Errors => count(self.errors),
            ModeField::Warnings => count(self.warnings),
            ModeField::Keys => some(keys).filter(|_| self.is_active),
            ModeField::Editing => self.editing.clone(),
            ModeField::Place => {
                let Some((line, column)) = self.place else { return Vec::new() };
                let text = item.text.as_deref().unwrap_or("{line}:{column}");
                let text = text.replace("{line}", &line.to_string());
                return vec![(text.replace("{column}", &column.to_string()), item.tone)];
            }
            ModeField::Servers => {
                // A server that is ready does not need space.
                let waiting = self.servers.iter().filter_map(|server| {
                    let tone = if server.is_off { ModeTone::Warning } else { item.tone };
                    server.state.map(|state| (format!("{} {state}", server.program), tone))
                });
                return waiting.collect();
            }
            ModeField::Notes => {
                return self.notes.iter().map(|note| (note.clone(), item.tone)).collect();
            }
            ModeField::Counts => {
                let text = |(name, count): &(String, u32)| (format!("{name} {count}"), item.tone);
                return self.counts.iter().map(text).collect();
            }
        };
        let Some(value) = value else { return Vec::new() };
        let text = item.one.as_ref().filter(|_| value == "1").or(item.text.as_ref());
        vec![(text.map_or("{}", String::as_str).replace("{}", &value), item.tone)]
    }
}

impl fmt::Display for ModeLine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let fields: Vec<_> = self.fields().into_iter().map(|field| field.text).collect();
        f.write_str(&fields.join("  "))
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
