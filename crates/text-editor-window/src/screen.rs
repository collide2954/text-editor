use std::ops::Range;

pub use text_editor_interface::text::{cut, moves_text};
use text_editor_protocol::{Fault, Kind, Span};
use text_editor_text::{Change, Document, Motion, Place, Side, Text};
use unicode_width::UnicodeWidthChar;

use crate::colors::{self, Colors};
use crate::completion::ListPane;
use crate::differences::{Differences, Novelty};
use crate::documentation::DocumentationPane;
use crate::listing::{Piece, RowIcon};
use crate::mode::ModeLine;
use crate::moves::Moves;
use crate::picture::{Picture, PictureRow};
use crate::terminal::TerminalPane;

const TAB: usize = 4;

/// A run of characters with the same highlight.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Part {
    pub cell: usize,
    pub text: String,
    pub kind: Option<Kind>,
}

/// The cells of a diagnostic in a row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mark {
    pub cells: Range<usize>,
    pub is_error: bool,
}

/// The cells of a match of the search in a row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub cells: Range<usize>,
    /// Whether the cursor is at this match.
    pub is_current: bool,
}

/// The marks in the fringes on both sides of a row.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Fringe {
    /// `Some(true)` if an error starts on the line, or `Some(false)` if only warnings do.
    pub has_error: Option<bool>,
    pub novelty: Option<Novelty>,
    pub is_after_deleted: bool,
    /// Whether lines were deleted after the last line of the document.
    pub is_before_deleted: bool,
    /// Whether the line is cut off at the left and at the right edge.
    pub is_cut: [bool; 2],
}

/// A visible line of the document, measured in cells.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Row {
    /// The line number, counted from 1.
    pub line: usize,
    pub parts: Vec<Part>,
    pub cursors: Vec<usize>,
    pub selected: Vec<Range<usize>>,
    pub faults: Vec<Mark>,
    /// The cells of links to a line of a file, in the output of the terminal.
    pub links: Vec<Range<usize>>,
    /// The matches of a search.
    pub found: Vec<Found>,
    pub is_current: bool,
    pub fringe: Fringe,
    /// The pieces of a line in a listing, which replace `parts`.
    pub pieces: Vec<Piece>,
    /// The icon before the name in a listing, if the theme has icons.
    pub icon: Option<RowIcon>,
    /// The part of a picture in this row.
    pub picture: Option<PictureRow>,
}

impl Row {
    /// Creates a row without highlights.
    pub fn plain(text: &str) -> Self {
        Self { parts: vec![Part { cell: 0, text: text.into(), kind: None }], ..Self::default() }
    }

    pub fn text(&self) -> String {
        self.parts.iter().map(|part| part.text.as_str()).collect()
    }
}

/// A pane below the file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Pane {
    Terminal(TerminalPane),
    Documentation(Box<DocumentationPane>),
}

/// The completion that `RET` accepts in a prompt, shown after the input.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Hint {
    /// The part of the completion after the input, or an arrow and the whole completion if it does
    /// not start with the input.
    pub rest: String,
    /// The keys and the description of a command, or the path of a file. Without a completion, this
    /// is the reason for it, or empty if nothing matches.
    pub about: String,
    pub is_path: bool,
    /// The position among all completions, counted from 1.
    pub place: usize,
    pub count: usize,
    /// Whether the `*Completions*` pane is open.
    pub has_pane: bool,
}

/// The content of a frame of the window.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Screen {
    pub rows: Vec<Row>,
    /// The rows above and below the visible ones, for a smooth scroll of the text.
    pub above: Vec<Row>,
    pub below: Vec<Row>,
    /// Whether the rows are a listing, which is drawn without line numbers and fringes.
    pub is_listing: bool,
    pub mode: ModeLine,
    /// The content of the minibuffer.
    pub bottom: String,
    /// The length in bytes of the label at the start of `bottom`, which stays visible when a long
    /// input is truncated.
    pub bottom_label: usize,
    pub bottom_cursor: Option<usize>,
    /// The bytes of `bottom` that are drawn in bold, such as the current parameter of a call. They
    /// stay visible when a long line is truncated.
    pub bottom_strong: Range<usize>,
    /// The text at the right end of the minibuffer, such as the number of matches of a search.
    pub note: String,
    /// The list above the minibuffer with the keys that can follow. The rows of the pane above it, or
    /// else those of the file, leave out as many rows.
    pub guide: Vec<Row>,
    pub terminal: Option<TerminalPane>,
    /// The read-only document that covers the terminal.
    pub documentation: Option<DocumentationPane>,
    /// The pane that was just closed, for its closing animation.
    pub leaving: Option<Pane>,
    pub list: Option<ListPane>,
    pub hint: Option<Hint>,
    /// Whether the next key is part of a command or answers a question. The window then disables
    /// the input method.
    pub wants_key: bool,
    pub moves: Moves,
}

impl Screen {
    /// Returns the pictures in all rows. A picture appears once for each of its rows.
    pub fn pictures(&self) -> impl Iterator<Item = &Picture> {
        let covering = self.documentation.iter().flat_map(|pane| &pane.rows);
        let leaving = self.leaving.iter().flat_map(|pane| match pane {
            Pane::Documentation(pane) => &pane.rows[..],
            Pane::Terminal(_) => &[],
        });
        let rows = self.above.iter().chain(&self.rows).chain(&self.below);
        let rows = rows.chain(covering).chain(leaving);
        rows.filter_map(|row| row.picture.as_ref().map(|row| &row.picture))
    }
}

/// The visible part of the document.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct View {
    pub top: usize,
    pub left: usize,
    pub rows: usize,
    pub cells: usize,
}

/// A view before and after the list above the minibuffer has covered its last rows.
#[derive(Clone, Copy, Debug)]
pub struct Covered {
    whole: View,
    rest: View,
}

impl View {
    /// Leaves out the last `count` rows. The view scrolls only if the line of the cursor would no
    /// longer be visible.
    pub fn cover(&mut self, count: usize, line: usize, covered: &mut Option<Covered>) {
        let rows = self.rows.saturating_sub(count).max(1);
        let is_known = |old: &Covered| old.whole == *self && old.rest.rows == rows;
        let last_top =
            if self.lines().contains(&line) { (line + 1).saturating_sub(rows) } else { 0 };
        let rest = Self { top: self.top.max(last_top), rows, ..*self };
        let rest = covered.filter(is_known).map_or(rest, |old| old.rest);
        *covered = (count > 0).then_some(Covered { whole: *self, rest });
        *self = rest;
    }

    /// Returns to the view before [`View::cover`]. If the user has scrolled in the meantime, the text
    /// stays where it is.
    pub fn uncover(&mut self, covered: &mut Option<Covered>) {
        let Some(Covered { whole, rest }) = covered else { return };
        if *self != *rest {
            (*whole, *rest) = (Self { rows: whole.rows, ..*self }, *self);
        }
        *self = *whole;
    }

    /// Scrolls by the smallest distance that makes the cursor visible.
    pub fn follow(&mut self, document: &Document) {
        self.reveal(document.text(), document.selections().primary().head);
    }

    /// Scrolls by the smallest distance that makes a position visible.
    pub fn reveal(&mut self, text: &Text, position: usize) {
        let Place { line, column } = text.place(position);
        let last_top = line.saturating_sub(self.rows.saturating_sub(1));
        self.top = self.top.clamp(last_top.min(line), line);
        let cell = cell(&text.line(line).unwrap_or_default(), column);
        let last_left = (cell + 1).saturating_sub(self.cells);
        self.left = self.left.clamp(last_left.min(cell), cell);
        if cell < self.cells {
            self.left = 0;
        }
    }

    /// The number of lines in a scroll by a page, which keeps two lines visible.
    fn page(&self) -> usize {
        self.rows.saturating_sub(2).max(1)
    }

    /// Scrolls down by a page, up to the last page, and returns the motion that keeps the cursor in
    /// its row. On the last page, the motion ends at the last line.
    pub fn page_down(&mut self, text: &Text) -> Motion {
        let last = text.line_count().saturating_sub(self.rows);
        self.top = (self.top + self.page()).min(last.max(self.top));
        Motion::LinesDown(self.page())
    }

    /// Scrolls up by a page, as `page_down` scrolls down.
    pub fn page_up(&mut self) -> Motion {
        self.top = self.top.saturating_sub(self.page());
        Motion::LinesUp(self.page())
    }

    /// Scrolls to a cursor that is not visible, with a third of the rows above it.
    pub fn approach(&mut self, document: &Document) {
        let line = document.text().place(document.selections().primary().head).line;
        if !(self.top..self.top + self.rows).contains(&line) {
            self.top = line.saturating_sub(self.rows / 3);
        }
    }

    /// Scrolls after a change from `old` to `new`, so that the line of the cursor keeps its row, or
    /// the first visible line if the cursor is not visible. `cursor` is its position in `old`.
    /// A document that fits into the view stays whole.
    pub fn keep_row(&mut self, cursor: usize, change: &Change, old: &Text, new: &Text) {
        if self.top == 0 && new.line_count() <= self.rows {
            return;
        }
        let line = old.place(cursor).line;
        let is_shown = (self.top..self.top + self.rows).contains(&line);
        let line = if is_shown { line } else { self.top };
        let new_line = new.place(change.map(old.line_start(line), Side::After)).line;
        self.top = (self.top + new_line).saturating_sub(line);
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

    /// Returns the row and the cell of a position, or `None` if its line is not visible.
    pub fn cell(&self, text: &Text, position: usize) -> Option<(usize, usize)> {
        let Place { line, column } = text.place(position);
        let row = line.checked_sub(self.top).filter(|row| *row < self.rows)?;
        let cell = cell(&text.line(line)?, column).saturating_sub(self.left);
        Some((row, cell.min(self.cells - 1)))
    }

    /// Returns the range of the visible lines, which can end after the last line.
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

    /// Adds the matches of a search to the rows. `current` is the index of the match at the cursor.
    pub fn mark_found(
        &self,
        rows: &mut [Row],
        text: &Text,
        matches: &[Range<usize>],
        current: Option<usize>,
    ) {
        for row in rows {
            row.found = self.found(text, row.line - 1, matches, current);
        }
    }

    /// Returns the visible cells of the matches in a line. It reads the line once, because a long
    /// line can have thousands of matches.
    fn found(
        &self,
        text: &Text,
        line: usize,
        matches: &[Range<usize>],
        current: Option<usize>,
    ) -> Vec<Found> {
        let (start, end) = (text.line_start(line), text.line_end(line));
        let mut index = matches.partition_point(|range| range.end <= start);
        if matches.get(index).is_none_or(|range| range.start > end) {
            return Vec::new();
        }
        let content = text.line(line).unwrap_or_default();
        let shown = self.left..self.left + self.cells;
        let mut found: Vec<(usize, Found)> = Vec::new();
        let mut at = 0;
        // The line ending counts as one cell, as in a selection.
        for (position, character) in (start..).zip(content.chars().chain(['\n'])) {
            let next = at + width(character, at);
            while matches.get(index).is_some_and(|range| range.end <= position) {
                index += 1;
            }
            let Some(range) = matches.get(index).filter(|_| at < shown.end) else { break };
            if range.contains(&position) && next > shown.start && next > at {
                let cells = at.max(shown.start) - shown.start..next.min(shown.end) - shown.start;
                match found.last_mut().filter(|(last, _)| *last == index) {
                    Some((_, last)) => last.cells.end = cells.end,
                    None => {
                        found.push((index, Found { cells, is_current: current == Some(index) }));
                    }
                }
            }
            at = next;
        }
        found.into_iter().map(|(_, found)| found).collect()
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

    /// Returns the visible cells of a line that a range covers. A line ending counts as one cell.
    pub fn covered(&self, text: &Text, line: usize, range: &Range<usize>) -> Option<Range<usize>> {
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
/// Returns the width of a character that starts at the cell `at` of its line.
pub fn width(character: char, at: usize) -> usize {
    if character == '\t' { TAB - at % TAB } else { character.width().unwrap_or(1) }
}

/// Returns the cell where a column of a line starts.
fn cell(line: &str, column: usize) -> usize {
    line.chars().take(column).fold(0, |at, character| at + width(character, at))
}

/// Returns the visible parts of a line, and whether the line is cut off on the right.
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
                    '\u{2028}' | '\u{2029}' => text.push('\u{fffd}'),
                    _ if character.is_control() => text.push('\u{fffd}'),
                    _ => text.push(character),
                }
            }
        }
        at = next;
    }
    (parts, at > shown.end)
}
/// Returns the width of a string without tabs, in cells.
pub fn length(text: &str) -> usize {
    cell(text, usize::MAX)
}

/// Truncates the start of a string that is wider than `cells`, and adds an ellipsis.
pub fn cut_start(text: &str, cells: usize) -> String {
    if length(text) <= cells {
        return text.to_owned();
    }
    // The width of a tab depends on the characters before it.
    let starts = text.char_indices().map(|(start, _)| start).skip(1);
    let mut ends = starts.map(|start| format!("\u{2026}{}", &text[start..]));
    ends.find(|end| length(end) <= cells).unwrap_or_else(|| "\u{2026}".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_loses_its_start_and_fits() {
        assert_eq!(cut_start("/home/work", 10), "/home/work");
        assert_eq!(cut_start("/home/work", 6), "\u{2026}/work");
        assert_eq!(cut_start("/日本/a", 5), "\u{2026}本/a");
        // The width of the tab changes with its place.
        let whole = "/home/a\tb";
        for (cells, expected) in
            [(9, whole), (8, "\u{2026}/a\tb"), (4, "\u{2026}b"), (1, "\u{2026}")]
        {
            assert_eq!(cut_start(whole, cells), expected, "{cells}");
        }
    }
}
