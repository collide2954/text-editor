use std::ops::Range;

use text_editor_text::{Document, Place, Text};
use unicode_width::UnicodeWidthChar;

const TAB: usize = 4;

/// One line of the text as the screen shows it, measured in cells.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    /// The number of the line, counted from one.
    pub line: usize,
    pub text: String,
    pub cursors: Vec<usize>,
    pub selected: Vec<Range<usize>>,
    pub is_current: bool,
}

/// All that the window draws.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Screen {
    pub rows: Vec<Row>,
    pub name: String,
    pub is_modified: bool,
    pub place: String,
    pub bottom: String,
    pub bottom_cursor: Option<usize>,
    /// The names and keys of the commands that match, with the best one first.
    pub choices: Vec<(String, String)>,
}

/// The part of the text that is on the screen.
#[derive(Clone, Copy, Debug, Default)]
pub struct View {
    pub top: usize,
    pub left: usize,
    pub rows: usize,
    pub cells: usize,
}

impl View {
    /// Moves as little as possible, so that the cursor is on the screen.
    pub fn follow(&mut self, document: &Document) {
        let text = document.text();
        let Place { line, column } = text.place(document.selections().primary().head);
        let last_top = line.saturating_sub(self.rows.saturating_sub(1));
        self.top = self.top.clamp(last_top.min(line), line);
        let cell = cell(&text.line(line).unwrap_or_default(), column);
        let last_left = (cell + 1).saturating_sub(self.cells);
        self.left = self.left.clamp(last_left.min(cell), cell);
        if cell < self.cells {
            self.left = 0;
        }
    }

    pub fn scroll(&mut self, lines: isize, text: &Text) {
        self.top = self.top.saturating_add_signed(lines).min(text.line_count() - 1);
    }

    pub fn position(&self, text: &Text, row: usize, cell: usize) -> usize {
        let line = self.top + row;
        let Some(content) = text.line(line) else { return text.len() };
        let wanted = self.left + cell;
        let mut at = 0;
        let column = content.chars().take_while(|&character| {
            let next = at + width(character, at);
            let before = wanted >= next || wanted > at && wanted - at > next - wanted;
            at = next;
            before
        });
        text.position(Place { line, column: column.count() })
    }

    pub fn rows(&self, document: &Document) -> Vec<Row> {
        let text = document.text();
        let current = text.place(document.selections().primary().head).line;
        let lines = self.top..text.line_count().min(self.top + self.rows);
        lines.map(|line| self.row(document, line, line == current)).collect()
    }

    fn row(&self, document: &Document, line: usize, is_current: bool) -> Row {
        let text = document.text();
        let content = text.line(line).unwrap_or_default();
        let (start, end) = (text.line_start(line), text.line_end(line));
        let shown = self.left..self.left + self.cells;
        let mut row = Row {
            line: line + 1,
            text: cells(&content, &shown),
            cursors: Vec::new(),
            selected: Vec::new(),
            is_current,
        };
        for selection in document.selections().iter() {
            if (start..=end).contains(&selection.head) {
                let cell = cell(&content, selection.head - start);
                if shown.contains(&cell) {
                    row.cursors.push(cell - self.left);
                }
            }
            let range = selection.range();
            if range.is_empty() || range.start > end || range.end <= start && line > 0 {
                continue;
            }
            let from = cell(&content, range.start.saturating_sub(start));
            let goes_on = range.end > end;
            let to = cell(&content, range.end.min(end).saturating_sub(start));
            let to = to + usize::from(goes_on);
            let from = from.max(shown.start) - self.left;
            let to = to.clamp(shown.start, shown.end) - self.left;
            if from < to {
                row.selected.push(from..to);
            }
        }
        row
    }
}

fn width(character: char, at: usize) -> usize {
    if character == '\t' { TAB - at % TAB } else { character.width().unwrap_or(1) }
}

/// The cell in which a column of a line starts.
fn cell(line: &str, column: usize) -> usize {
    line.chars().take(column).fold(0, |at, character| at + width(character, at))
}

fn cells(line: &str, shown: &Range<usize>) -> String {
    let mut result = String::new();
    let mut at = 0;
    for character in line.chars() {
        if at >= shown.end {
            break;
        }
        let width = width(character, at);
        if character == '\t' {
            let visible = (at..at + width).filter(|cell| shown.contains(cell)).count();
            result.extend(std::iter::repeat_n(' ', visible));
        } else if at >= shown.start {
            result.push(if character.is_control() { '\u{fffd}' } else { character });
        } else if at + width > shown.start {
            result.push(' ');
        }
        at += width;
    }
    result
}

/// The number of cells that a text without tabs takes.
pub fn length(text: &str) -> usize {
    cell(text, usize::MAX)
}
