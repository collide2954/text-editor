use text_editor_protocol::{FileId, Grid, TerminalId};

use crate::mode::ModeLine;

/// The part of the window below the file, with a shell in it.
#[derive(Clone, Debug, Default)]
pub struct Terminal {
    /// Nothing until the host has started the shell.
    pub id: Option<TerminalId>,
    pub grid: Grid,
    /// What the user typed before the shell ran.
    pub early: Vec<u8>,
    /// The words of a command that waits for the shell, and the file with its folder.
    pub command: Option<(FileId, Vec<String>)>,
    pub rows: u16,
    pub cells: u16,
}

/// The pane of a terminal as the window draws it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TerminalPane {
    pub grid: Grid,
    /// The number of rows that the pane takes.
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

/// The rows of a terminal in a window with this many rows.
pub fn height(rows: usize) -> usize {
    (rows * 2 / 5).max(1)
}

/// The rows that the file has above a terminal. The mode line of the terminal takes two.
pub fn rest(rows: usize) -> usize {
    rows.saturating_sub(height(rows) + 2).max(1)
}

/// A pasted text as a program gets it. A text cannot end the marks around it by itself.
pub fn pasted(text: &str, has_marks: bool) -> String {
    let text = text.replace('\u{1b}', "").replace('\n', "\r");
    if has_marks { format!("\u{1b}[200~{text}\u{1b}[201~") } else { text }
}
