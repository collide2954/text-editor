use std::ops::Range;

use text_editor_protocol::{Fault, Kind, Span};
use text_editor_text::{Document, Place, Text};
use unicode_width::UnicodeWidthChar;

use crate::colors::{self, Colors};
use crate::completion::ListPane;
use crate::differences::{Differences, Novelty};
use crate::documentation::DocumentationPane;
use crate::listing::Piece;
use crate::mode::ModeLine;
use crate::moves::Moves;
use crate::terminal::TerminalPane;

const TAB: usize = 4;

/// Letters next to each other with one color.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Part {
    pub cell: usize,
    pub text: String,
    pub kind: Option<Kind>,
}

/// The cells with an error or a warning.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mark {
    pub cells: Range<usize>,
    pub is_error: bool,
}

/// The marks in the strips beside a row.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Fringe {
    /// An error begins in the line, or else a warning, which is false.
    pub has_error: Option<bool>,
    pub novelty: Option<Novelty>,
    pub is_after_deleted: bool,
    /// The last line of the text can also be before deleted lines.
    pub is_before_deleted: bool,
    /// The line goes on to the left and to the right of the screen.
    pub is_cut: [bool; 2],
}

/// One line of the text as the screen shows it, measured in cells.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Row {
    /// The number of the line, counted from one.
    pub line: usize,
    pub parts: Vec<Part>,
    pub cursors: Vec<usize>,
    pub selected: Vec<Range<usize>>,
    pub faults: Vec<Mark>,
    pub is_current: bool,
    pub fringe: Fringe,
    /// What a listing shows in place of the parts of a text.
    pub pieces: Vec<Piece>,
}

impl Row {
    pub fn text(&self) -> String {
        self.parts.iter().map(|part| part.text.as_str()).collect()
    }
}

/// A pane below the file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Pane {
    Terminal(TerminalPane),
    Documentation(DocumentationPane),
}

/// What RET takes in a prompt. It stands behind the text of the user.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Hint {
    /// The letters that are not written yet, or the whole name if it starts in another way.
    pub rest: String,
    /// The keys and the description of a command, or the path of a file.
    pub about: String,
    pub is_path: bool,
    /// Its place among all choices, from one.
    pub place: usize,
    pub count: usize,
    /// Whether a pane shows all choices.
    pub has_pane: bool,
}

/// All that the window draws.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Screen {
    pub rows: Vec<Row>,
    /// The rows around the others, as long as the text can glide.
    pub above: Vec<Row>,
    pub below: Vec<Row>,
    /// The rows are those of a listing, without numbers and fringes.
    pub is_listing: bool,
    pub mode: ModeLine,
    pub bottom: String,
    pub bottom_cursor: Option<usize>,
    pub terminal: Option<TerminalPane>,
    /// It takes the place of the terminal.
    pub documentation: Option<DocumentationPane>,
    /// The pane that was there before, as long as it can slide away.
    pub leaving: Option<Pane>,
    pub list: Option<ListPane>,
    pub hint: Option<Hint>,
    /// The next letter is a key of a command or an answer, and not a text.
    pub wants_key: bool,
    pub moves: Moves,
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

    /// Shows a cursor that is off the screen with some lines above it.
    pub fn approach(&mut self, document: &Document) {
        let line = document.text().place(document.selections().primary().head).line;
        if !(self.top..self.top + self.rows).contains(&line) {
            self.top = line.saturating_sub(self.rows / 3);
        }
    }

    /// Where the line starts that stays on its row when the text changes: the line of the cursor,
    /// or the first one if the cursor is off the screen.
    pub fn still_line(&self, document: &Document) -> usize {
        let text = document.text();
        let line = text.place(document.selections().primary().head).line;
        let is_shown = (self.top..self.top + self.rows).contains(&line);
        text.line_start(if is_shown { line } else { self.top })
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

    /// The row and the cell of a position that is on the screen.
    pub fn cell(&self, text: &Text, position: usize) -> Option<(usize, usize)> {
        let Place { line, column } = text.place(position);
        let row = line.checked_sub(self.top).filter(|row| *row < self.rows)?;
        let cell = cell(&text.line(line)?, column).saturating_sub(self.left);
        Some((row, cell.min(self.cells - 1)))
    }

    /// The lines on the screen.
    pub const fn lines(&self) -> Range<usize> {
        self.top..self.top + self.rows
    }

    pub fn rows(
        &self,
        lines: Range<usize>,
        document: &Document,
        colors: &Colors,
        faults: &[Fault],
        differences: &Differences,
    ) -> Vec<Row> {
        let text = document.text();
        let current = text.place(document.selections().primary().head).line;
        let lines = lines.start..lines.end.min(text.line_count());
        if lines.is_empty() {
            return Vec::new();
        }
        let (first, last) = (text.line_start(lines.start), text.line_end(lines.end - 1));
        let faults = faults.iter().filter(|fault| fault.start <= last && fault.end >= first);
        let faults: Vec<_> = faults.collect();
        let row = |line| {
            let mut row = self.row(document, line, colors.line(line));
            row.is_current = line == current;
            (row.fringe.novelty, row.fringe.is_after_deleted) = differences.line(line);
            let next = line + 1;
            row.fringe.is_before_deleted = next == text.line_count() && differences.line(next).1;
            for fault in &faults {
                if text.place(fault.start).line == line {
                    row.fringe.has_error = row.fringe.has_error.max(Some(fault.is_error));
                }
                let marked = fault.start..fault.end.max(fault.start + 1);
                if let Some(cells) = self.covered(text, line, &marked) {
                    row.faults.push(Mark { cells, is_error: fault.is_error });
                }
            }
            row
        };
        lines.map(row).collect()
    }

    fn row(&self, document: &Document, line: usize, spans: &[Span]) -> Row {
        let text = document.text();
        let content = text.line(line).unwrap_or_default();
        let (start, end) = (text.line_start(line), text.line_end(line));
        let shown = self.left..self.left + self.cells;
        let (parts, goes_on) = parts(&content, &shown, spans);
        let is_cut = [self.left > 0 && !content.is_empty(), goes_on];
        let fringe = Fringe { is_cut, ..Fringe::default() };
        let mut row = Row { line: line + 1, parts, fringe, ..Row::default() };
        for selection in document.selections().iter() {
            if (start..=end).contains(&selection.head) {
                let cell = cell(&content, selection.head - start);
                if shown.contains(&cell) {
                    row.cursors.push(cell - self.left);
                }
            }
            row.selected.extend(self.covered(text, line, &selection.range()));
        }
        row
    }

    /// The cells of a line that a part of the text covers. A line end counts as one cell.
    fn covered(&self, text: &Text, line: usize, range: &Range<usize>) -> Option<Range<usize>> {
        let (start, end) = (text.line_start(line), text.line_end(line));
        if range.is_empty() || range.start > end || range.end <= start {
            return None;
        }
        let content = text.line(line).unwrap_or_default();
        let from = cell(&content, range.start.saturating_sub(start));
        let to = cell(&content, range.end.min(end) - start) + usize::from(range.end > end);
        let from = from.max(self.left) - self.left;
        let to = to.clamp(self.left, self.left + self.cells) - self.left;
        (from < to).then_some(from..to)
    }
}
fn width(character: char, at: usize) -> usize {
    if character == '\t' { TAB - at % TAB } else { character.width().unwrap_or(1) }
}

/// The cell in which a column of a line starts.
fn cell(line: &str, column: usize) -> usize {
    line.chars().take(column).fold(0, |at, character| at + width(character, at))
}

/// The parts of a line on the screen, and whether it goes on after them.
fn parts(line: &str, shown: &Range<usize>, spans: &[Span]) -> (Vec<Part>, bool) {
    let mut parts: Vec<Part> = Vec::new();
    let mut at = 0;
    for (column, character) in line.chars().enumerate() {
        if at >= shown.end {
            return (parts, true);
        }
        let next = at + width(character, at);
        if next > shown.start {
            let kind = colors::at(spans, column);
            let is_cut = at < shown.start;
            let cell = at.max(shown.start) - shown.start;
            if parts.last().is_none_or(|part| part.kind != kind) {
                parts.push(Part { cell, text: String::new(), kind });
            }
            if let Some(Part { text, .. }) = parts.last_mut() {
                match character {
                    '\t' => text.extend((at..next).filter(|at| shown.contains(at)).map(|_| ' ')),
                    _ if is_cut => text.push(' '),
                    _ if character.is_control() => text.push('\u{fffd}'),
                    _ => text.push(character),
                }
            }
        }
        at = next;
    }
    (parts, at > shown.end)
}
/// The number of cells that a text without tabs takes.
pub fn length(text: &str) -> usize {
    cell(text, usize::MAX)
}

/// The end of a text that is too long for its cells.
pub fn cut_start(text: &str, cells: usize) -> String {
    let mut left = length(text);
    if left <= cells {
        return text.to_owned();
    }
    let gone = text.chars().take_while(|character| {
        let is_gone = left >= cells.max(1);
        left -= width(*character, 0);
        is_gone
    });
    format!("\u{2026}{}", text.chars().skip(gone.count()).collect::<String>())
}

/// The start of a text that is too long for its cells.
pub fn cut(text: &str, cells: usize) -> String {
    if length(text) <= cells {
        return text.to_owned();
    }
    let mut used = 1;
    let fitting = text.chars().take_while(|character| {
        used += width(*character, used);
        used <= cells
    });
    let mut start: String = fitting.collect();
    if cells > 0 {
        start.push('\u{2026}');
    }
    start
}
