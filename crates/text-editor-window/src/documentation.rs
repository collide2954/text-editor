use crate::mode::{self, ModeLine};
use crate::screen::length;

/// A text to read in the pane below the file.
#[derive(Clone, Debug, Default)]
pub struct Documentation {
    name: String,
    language: &'static str,
    text: String,
    width: usize,
    lines: Vec<String>,
    top: usize,
}

/// The pane of a text as the window draws it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DocumentationPane {
    pub lines: Vec<String>,
    /// What stands beside the lines in a list of choices, and the cell where it starts.
    pub details: Vec<String>,
    pub detail_cell: usize,
    pub chosen: Option<usize>,
    /// The number of rows that the pane takes.
    pub height: usize,
    pub mode: ModeLine,
}

impl Documentation {
    /// All that is known about a name.
    pub fn help(title: &str, text: &str) -> Self {
        let text = format!("{title}\n\n{text}").trim().replace('\t', "    ");
        Self { name: "*help*".into(), language: "Help", text, ..Self::default() }
    }

    /// The choices of a prompt.
    pub fn completions(text: String) -> Self {
        Self { name: "*Completions*".into(), language: "Completions", text, ..Self::default() }
    }

    /// A look at a file.
    pub fn preview(name: &str, text: &str) -> Self {
        let text = text.replace('\t', "    ");
        Self { name: name.into(), language: "Preview", text, ..Self::default() }
    }

    pub fn is_same(&self, other: &Self) -> bool {
        (&self.name, &self.text) == (&other.name, &other.text)
    }

    pub fn mode(&self) -> ModeLine {
        ModeLine {
            signs: mode::signs(false, true, false),
            name: self.name.clone(),
            language: self.language.into(),
            ..ModeLine::default()
        }
    }

    /// Breaks the lines for a pane with this many cells in a row.
    pub fn fit(&mut self, width: usize, height: usize) {
        let width = width.max(1);
        if self.width != width {
            self.width = width;
            self.lines = self.text.lines().flat_map(|line| wrapped(line, width)).collect();
        }
        self.scroll(0, height);
    }

    pub fn scroll(&mut self, lines: isize, height: usize) {
        let last = self.lines.len().saturating_sub(height);
        self.top = self.top.saturating_add_signed(lines).min(last);
    }

    pub fn pane(&self, height: usize, is_active: bool) -> DocumentationPane {
        let lines = self.lines.iter().skip(self.top).take(height).cloned().collect();
        let part = mode::part(self.top, height, self.lines.len());
        let mode = ModeLine { part, is_active, ..self.mode() };
        DocumentationPane { lines, height, mode, ..DocumentationPane::default() }
    }
}

/// Breaks a line between its words, and a word only when it is longer than a row.
fn wrapped(line: &str, width: usize) -> Vec<String> {
    let mut rows = vec![String::new()];
    let mut used = 0;
    for word in line.split_inclusive(' ') {
        let cells = length(word.trim_end());
        if used > 0 && used + cells > width {
            rows.push(String::new());
            used = 0;
        }
        for character in word.chars() {
            let cells = length(character.encode_utf8(&mut [0; 4]));
            if used + cells > width && character != ' ' {
                rows.push(String::new());
                used = 0;
            }
            if let Some(row) = rows.last_mut() {
                row.push(character);
            }
            used += cells;
        }
    }
    for row in &mut rows {
        row.truncate(row.trim_end().len());
    }
    rows
}
