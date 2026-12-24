use crate::mode::{self, ModeLine};
use crate::screen::length;

/// The full text about a name, in the pane below the file.
#[derive(Clone, Debug, Default)]
pub struct Documentation {
    text: String,
    width: usize,
    lines: Vec<String>,
    top: usize,
}

/// The pane of a documentation as the window draws it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocumentationPane {
    pub lines: Vec<String>,
    /// The number of rows that the pane takes.
    pub height: usize,
    pub mode: ModeLine,
}

impl Documentation {
    pub fn new(title: &str, text: &str) -> Self {
        Self { text: format!("{title}\n\n{text}").trim().replace('\t', "    "), ..Self::default() }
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
        let mode = ModeLine {
            signs: mode::signs(false, true, false),
            name: "*help*".into(),
            part: mode::part(self.top, height, self.lines.len()),
            language: "Help".into(),
            is_active,
            ..ModeLine::default()
        };
        DocumentationPane { lines, height, mode }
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
