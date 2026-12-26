use text_editor_plugin::PositionFormat;
use text_editor_protocol::{Call, Code, Grid, TerminalId};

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
    /// A command that runs in a folder.
    Command { folder: String, words: Vec<String> },
    /// Code for the interpreter.
    Code(Code),
}

impl Input {
    /// Returns the call that sends the input to a terminal.
    pub fn call(self, terminal: TerminalId) -> Call {
        match self {
            Self::Command { folder, words } => Call::Run { terminal, folder, words },
            Self::Code(code) => Call::RunCode { terminal, code },
        }
    }
}

impl Terminal {
    pub fn show(&mut self, grid: Grid, formats: &[PositionFormat]) {
        self.grid = grid;
        self.find_links(formats);
    }

    pub fn find_links(&mut self, formats: &[PositionFormat]) {
        let links = links(&self.grid, formats);
        if links != self.links {
            self.followed = None;
            self.links = links;
        }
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
    /// Leaves out the last `count` rows, or some of the first ones if the cursor is in the last.
    #[must_use]
    pub fn cover(mut self, count: usize) -> Self {
        let first = first_row(&self.grid, self.height, count);
        self.height = self.height.saturating_sub(count).max(1);
        self.grid.rows.drain(..first.min(self.grid.rows.len()));
        if let Some((row, _)) = &mut self.grid.cursor {
            *row = row.saturating_sub(u16::try_from(first).unwrap_or(u16::MAX));
        }
        self.links.retain(|link| link.row >= first);
        for link in &mut self.links {
            link.row -= first;
        }
        self
    }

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

/// Returns the first visible row of a pane that leaves out `count` of its `height` rows.
pub fn first_row(grid: &Grid, height: usize, count: usize) -> usize {
    let cursor = grid.cursor.filter(|_| count > 0);
    let rows = height.saturating_sub(count).max(1);
    cursor.map_or(0, |(row, _)| (usize::from(row) + 1).saturating_sub(rows))
}

/// Returns the height of the pane below the file in a window with `rows` rows. A pane with a short
/// document is not as high.
pub fn height(rows: usize) -> usize {
    (rows * 2 / 5).max(1)
}

/// Returns the height of the file above an open pane with `pane` rows. The mode line of the pane takes
/// two rows.
pub fn rest(rows: usize, pane: usize) -> usize {
    rows.saturating_sub(pane + 2).max(1)
}

/// Converts pasted text to the input of a program. Escape characters are removed, so that the text
/// cannot end the bracketed paste.
pub fn pasted(text: &str, has_marks: bool) -> String {
    let text = text.replace('\u{1b}', "").replace('\n', "\r");
    if has_marks { format!("\u{1b}[200~{text}\u{1b}[201~") } else { text }
}
