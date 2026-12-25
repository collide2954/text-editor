use crate::mode::{self, ModeLine};
use crate::screen::length;

/// A read-only document in the pane below the file.
#[derive(Clone, Debug, Default)]
pub struct Documentation {
    name: String,
    language: &'static str,
    text: String,
    width: usize,
    lines: Vec<String>,
    top: usize,
}

/// The visible part of a read-only document.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DocumentationPane {
    pub lines: Vec<String>,
    /// The text beside each line in a list of completions, such as key bindings.
    pub details: Vec<String>,
    /// The cell where `details` starts.
    pub detail_cell: usize,
    pub chosen: Option<usize>,
    /// The height of the pane in rows.
    pub height: usize,
    pub mode: ModeLine,
}

impl Documentation {
    /// Creates the `*help*` buffer with the documentation of a name.
    pub fn help(title: &str, text: &str) -> Self {
        let text = format!("{title}\n\n{text}").trim().replace('\t', "    ");
        Self { name: "*help*".into(), language: "Help", text, ..Self::default() }
    }

    /// Creates the `*Completions*` buffer with the completions of a prompt.
    pub fn completions(text: String) -> Self {
        Self { name: "*Completions*".into(), language: "Completions", text, ..Self::default() }
    }

    /// Creates the preview of a file.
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

    /// Wraps the lines at `width` cells, and limits the scroll position to the last page.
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

/// Wraps a line between words. A word is split only if it is longer than a row.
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
