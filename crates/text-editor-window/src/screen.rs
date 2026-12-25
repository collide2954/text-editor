use std::ops::Range;

use text_editor_protocol::{Fault, Kind, Span};
use text_editor_text::{Document, Place, Text};
use unicode_width::UnicodeWidthChar;

use crate::colors::{self, Colors};
use crate::completion::ListPane;
use crate::differences::{Differences, Novelty};
use crate::documentation::DocumentationPane;
use crate::mode::ModeLine;
use crate::moves::Moves;
use crate::results::{Heights, Results, Tone};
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

/// One line of the text as the screen shows it, or a line of a result below it, measured in cells.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Row {
    /// The number of the line, counted from one.
    pub line: usize,
    /// The row is not in the text. It belongs to a result.
    pub result: Option<Tone>,
    pub parts: Vec<Part>,
    pub cursors: Vec<usize>,
    pub selected: Vec<Range<usize>>,
    pub faults: Vec<Mark>,
    pub is_current: bool,
    pub fringe: Fringe,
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
    /// The number of the first row among all rows, from zero.
    pub top: usize,
    /// The rows around the others, as long as the text can glide.
    pub above: Vec<Row>,
    pub below: Vec<Row>,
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

/// A line with its place on the screen.
#[derive(Clone, Copy, Debug)]
pub struct Anchor {
    /// The start of the line.
    pub position: usize,
    /// The rows between the first one and the line.
    row: usize,
    /// How many of its own rows are above the screen.
    skip: usize,
}

/// The part of the text that is on the screen.
#[derive(Clone, Copy, Debug, Default)]
pub struct View {
    /// The first line.
    pub top: usize,
    /// How many rows of the first line are above the screen. The line itself is one of them.
    skip: usize,
    pub left: usize,
    pub rows: usize,
    pub cells: usize,
    /// The next result comes onto the screen.
    pub reveals: bool,
}

impl View {
    /// The number of the first row among all rows.
    pub fn first(&self, heights: &Heights) -> usize {
        heights.row(self.top) + self.skip.min(heights.below(self.top))
    }

    fn show(&mut self, row: usize, heights: &Heights) {
        (self.top, self.skip) = heights.line(row);
    }

    /// Moves as little as possible, so that the cursor is on the screen.
    pub fn follow(&mut self, document: &Document, heights: &Heights) {
        let text = document.text();
        let Place { line, column } = text.place(document.selections().primary().head);
        let row = heights.row(line);
        let last_first = row.saturating_sub(self.rows.saturating_sub(1));
        self.show(self.first(heights).clamp(last_first, row), heights);
        let cell = cell(&text.line(line).unwrap_or_default(), column);
        let last_left = (cell + 1).saturating_sub(self.cells);
        self.left = self.left.clamp(last_left.min(cell), cell);
        if cell < self.cells {
            self.left = 0;
        }
    }

    /// Moves down as far as the result below the cursor needs, if the user waits for it, but keeps
    /// the cursor. Says whether something moved.
    pub fn reveal(&mut self, document: &Document, heights: &Heights) -> bool {
        if !self.reveals {
            return false;
        }
        let line = document.text().place(document.selections().primary().head).line;
        let Some(end) = heights.next_end(line) else { return false };
        let old = self.first(heights);
        let new = old.max(end.saturating_sub(self.rows).min(heights.row(line)));
        self.show(new, heights);
        new != old
    }

    /// Shows a cursor that is off the screen with some lines above it.
    pub fn approach(&mut self, document: &Document, heights: &Heights) {
        let line = document.text().place(document.selections().primary().head).line;
        let row = heights.row(line);
        if !self.shown(heights).contains(&row) {
            self.show(row.saturating_sub(self.rows / 3), heights);
        }
    }

    /// What stays in its place while the text or the results change: the line of the cursor, or the
    /// first one if the cursor is off the screen.
    pub fn anchor(&self, document: &Document, heights: &Heights) -> Anchor {
        let text = document.text();
        let line = text.place(document.selections().primary().head).line;
        let is_shown = self.shown(heights).contains(&heights.row(line));
        let line = if is_shown { line } else { self.top };
        let (first, row) = (self.first(heights), heights.row(line));
        let (row, skip) = (row.saturating_sub(first), first.saturating_sub(row));
        Anchor { position: text.line_start(line), row, skip }
    }

    pub fn hold(&mut self, anchor: Anchor, text: &Text, heights: &Heights) {
        let line = text.place(anchor.position).line;
        let first = heights.row(line) + anchor.skip.min(heights.below(line));
        self.show(first.saturating_sub(anchor.row), heights);
    }

    pub fn scroll(&mut self, rows: isize, text: &Text, heights: &Heights) {
        let last = heights.count(text.line_count()) - 1;
        self.show(self.first(heights).saturating_add_signed(rows).min(last), heights);
    }

    /// The position at a row and a cell of the screen. A row of a result stands for the end of its
    /// line.
    pub fn position(&self, text: &Text, heights: &Heights, row: usize, cell: usize) -> usize {
        let (line, below) = heights.line(self.first(heights) + row);
        let Some(content) = text.line(line) else { return text.len() };
        if below > 0 {
            return text.line_end(line);
        }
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
    pub fn cell(&self, text: &Text, heights: &Heights, position: usize) -> Option<(usize, usize)> {
        let Place { line, column } = text.place(position);
        let row = heights.row(line).checked_sub(self.first(heights));
        let row = row.filter(|row| *row < self.rows)?;
        let cell = cell(&text.line(line)?, column).saturating_sub(self.left);
        Some((row, cell.min(self.cells - 1)))
    }

    /// The rows on the screen among all rows.
    pub fn shown(&self, heights: &Heights) -> Range<usize> {
        let first = self.first(heights);
        first..first + self.rows
    }

    /// The number of lines from the cursor to the one that is a screen below or above it.
    pub fn page(&self, document: &Document, heights: &Heights, is_down: bool) -> usize {
        let line = document.text().place(document.selections().primary().head).line;
        let (row, rows) = (heights.row(line), self.rows.saturating_sub(2).max(1));
        let other = if is_down { row + rows } else { row.saturating_sub(rows) };
        let (other, below) = heights.line(other);
        // On the way down, a result must not hold the cursor.
        let other = other + usize::from(is_down && below > 0);
        other.abs_diff(line).max(1)
    }

    /// Puts the rows of the results with these numbers between the rows of the lines.
    pub fn with_results(
        &self,
        shown: Range<usize>,
        lines: Vec<Row>,
        text: &Text,
        results: &Results,
        heights: &Heights,
    ) -> Vec<Row> {
        let mut lines = lines.into_iter();
        let row = |row| match heights.line(row) {
            (_, 0) => lines.next(),
            (line, below) => {
                let (content, tone) = results.row(text, line, below - 1)?;
                let (parts, goes_on) = parts(content, &(0..self.cells), &[]);
                let fringe = Fringe { is_cut: [false, goes_on], ..Fringe::default() };
                Some(Row { line: line + 1, result: Some(tone), parts, fringe, ..Row::default() })
            }
        };
        shown.filter_map(row).collect()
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
