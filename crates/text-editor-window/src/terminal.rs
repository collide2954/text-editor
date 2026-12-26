use text_editor_protocol::{Call, Code, FileId, Grid, TerminalId};

use crate::link::{Link, links};
use crate::mode::ModeLine;

/// The terminal below the file, which runs a shell.
#[derive(Clone, Debug, Default)]
pub struct Terminal {
    /// The ID on the host, or `None` until the host has started the shell.
    pub id: Option<TerminalId>,
    pub grid: Grid,
    pub links: Vec<Link>,
    /// The index of the link that `open-link` opened last.
    pub followed: Option<usize>,
    /// The input that waits until the shell runs.
    pub early: Vec<u8>,
    /// The command or the code that waits until the shell runs.
    pub waiting: Option<Input>,
    /// The size on the host.
    pub rows: u16,
    pub cells: u16,
}

/// Input that the editor creates from a file.
#[derive(Clone, Debug)]
pub enum Input {
    /// A command that runs in the folder of the file.
    Command { file: FileId, words: Vec<String> },
    /// Code for the interpreter.
    Code(Code),
}

impl Input {
    /// Returns the call that sends the input to a terminal.
    pub fn call(self, terminal: TerminalId) -> Call {
        match self {
            Self::Command { file, words } => Call::Run { terminal, file, words },
            Self::Code(code) => Call::RunCode { terminal, code },
        }
    }
}

impl Terminal {
    pub fn show(&mut self, grid: Grid) {
        let links = links(&grid);
        if links != self.links {
            self.followed = None;
        }
        (self.grid, self.links) = (grid, links);
    }
}

/// The visible content of the terminal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TerminalPane {
    pub grid: Grid,
    pub links: Vec<Link>,
    /// The height of the pane in rows.
    pub height: usize,
    pub is_active: bool,
}

impl TerminalPane {
    pub fn mode(&self) -> ModeLine {
        ModeLine {
            signs: "U:%*-".into(),
            name: "*terminal*".into(),
            part: "Bot".into(),
            language: "Terminal".into(),
            is_active: self.is_active,
            ..ModeLine::default()
        }
    }
}

/// Returns the height of the pane below the file in a window with `rows` rows.
pub fn height(rows: usize) -> usize {
    (rows * 2 / 5).max(1)
}

/// Returns the height of the file above an open pane. The mode line of the pane takes two rows.
pub fn rest(rows: usize) -> usize {
    rows.saturating_sub(height(rows) + 2).max(1)
}

/// Converts pasted text to the input of a program. Escape characters are removed, so that the text
/// cannot end the bracketed paste.
pub fn pasted(text: &str, has_marks: bool) -> String {
    let text = text.replace('\u{1b}', "").replace('\n', "\r");
    if has_marks { format!("\u{1b}[200~{text}\u{1b}[201~") } else { text }
}
