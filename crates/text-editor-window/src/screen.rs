use std::ops::Range;

pub use text_editor_interface::text::{cut, moves_text};
use text_editor_plugin::keys::{Cursor, Edge, Scroll};
use text_editor_protocol::{Fault, Kind, Span};
use text_editor_text::{Change, Document, Motion, Place, Side, Text};
use unicode_width::UnicodeWidthChar;

use crate::blocks::{Blocks, Heights};
use crate::buttons::RowButton;
use crate::colors::{self, Colors};
use crate::completion::ListPane;
use crate::conflicts::Version;
use crate::differences::{Differences, Novelty};
use crate::documentation::DocumentationPane;
use crate::listing::{Piece, RowIcon};
use crate::mode::{self, ModeLine};
use crate::moves::Moves;
use crate::picture::{Picture, PictureRow};
use crate::plugin_view::AllPictures;
use crate::swatch::{Swatch, swatches};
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
    /// The index of the match among all matches.
    pub index: usize,
    /// Whether the cursor is at this match.
    pub is_current: bool,
}

/// The keys that jump to a place in a row. They cover the text there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Label {
    pub cell: usize,
    pub text: String,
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

/// A visible line of the document or of a block below it, measured in cells.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Row {
    /// The line number, counted from 1.
    pub line: usize,
    /// Whether the row belongs to a block of a plugin, which is below the line and not part of the
    /// document.
    pub is_block: bool,
    pub parts: Vec<Part>,
    pub cursors: Vec<usize>,
    pub selected: Vec<Range<usize>>,
    pub faults: Vec<Mark>,
    /// The cells of links to a line of a file, in the output of the terminal.
    pub links: Vec<Range<usize>>,
    /// The matches of a search.
    pub found: Vec<Found>,
    pub labels: Vec<Label>,
    /// The color values, which no part crosses.
    pub swatches: Vec<Swatch>,
    /// Whether the text is gray, so that the labels stand out.
    pub is_dimmed: bool,
    /// The cells of the bracket at the cursor and of its partner.
    pub brackets: Vec<Range<usize>>,
    pub is_current: bool,
    /// The version of a merge conflict that the line belongs to.
    pub version: Option<Version>,
    pub fringe: Fringe,
    /// The pieces of a line in a listing or in a block, which replace `parts`.
    pub pieces: Vec<Piece>,
    /// The icon before the name in a listing, if the theme has icons.
    pub icon: Option<RowIcon>,
    /// The parts of pictures in this row, beside each other.
    pub pictures: Vec<PictureRow>,
    /// The button of a plugin after the end of the line.
    pub button: Option<RowButton>,
}

impl Row {
    /// Creates a row without text for a line, counted from 1.
    pub fn empty(line: usize) -> Self {
        Self { line, ..Self::default() }
    }

    /// Creates a row without highlights.
    pub fn plain(text: &str) -> Self {
        Self { parts: vec![Part { cell: 0, text: text.into(), kind: None }], ..Self::default() }
    }

    pub fn text(&self) -> String {
        if self.parts.is_empty() {
            return joined(&self.pieces);
        }
        self.parts.iter().map(|part| part.text.as_str()).collect()
    }

    /// Divides the part around a cell, so that another part starts there.
    fn divide(&mut self, cell: usize) {
        let around = self
            .parts
            .iter()
            .position(|part| part.cell < cell && cell < part.cell + length(&part.text));
        let Some(index) = around else { return };
        let part = &mut self.parts[index];
        let mut at = part.cell;
        let start = part.text.char_indices().find(|(_, character)| {
            let is_there = at >= cell;
            at += width(*character, at);
            is_there
        });
        if let Some((start, _)) = start {
            let text = part.text.split_off(start);
            let kind = part.kind;
            self.parts.insert(index + 1, Part { cell, text, kind });
        }
    }

    /// Replaces the characters in these cells with spaces.
    pub fn clear(&mut self, cells: &Range<usize>) {
        let pieces = self.pieces.iter_mut().map(|piece| (piece.cell, &mut piece.text));
        let parts = self.parts.iter_mut().map(|part| (part.cell, &mut part.text));
        for (mut at, text) in pieces.chain(parts) {
            *text = text.chars().fold(String::new(), |mut text, character| {
                let own = at..at + width(character, at);
                at = own.end;
                if own.start < cells.end && cells.start < own.end {
                    text.extend(own.map(|_| ' '));
                } else {
                    text.push(character);
                }
                text
            });
        }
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
    /// The number of rows above the visible ones.
    pub top: usize,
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
    /// Whether a question in the minibuffer waits for an answer.
    pub has_question: bool,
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
    /// The shape of the cursor in the place with the keyboard focus.
    pub cursor: Cursor,
    /// Whether the next key is part of a command or answers a question. The window then disables
    /// the input method.
    pub wants_key: bool,
    pub moves: Moves,
}

impl Screen {
    /// Returns the height of the pane below the file in rows, with the list of keys in it.
    pub fn pane_rows(&self) -> Option<usize> {
        let height = self.documentation.as_ref().map(|pane| pane.height);
        let height = height.or(self.terminal.as_ref().map(|pane| pane.height));
        height.map(|rows| rows + self.guide.len())
    }

    /// Returns the pictures in all rows. A picture appears once for each of its rows.
    pub fn pictures(&self) -> impl Iterator<Item = &Picture> {
        let covering = self.documentation.iter().flat_map(|pane| &pane.rows);
        let leaving = self.leaving.iter().flat_map(|pane| match pane {
            Pane::Documentation(pane) => &pane.rows[..],
            Pane::Terminal(_) => &[],
        });
        let rows = self.above.iter().chain(&self.rows).chain(&self.below);
        let rows = rows.chain(covering).chain(leaving);
        rows.flat_map(|row| &row.pictures).map(|row| &row.picture)
    }
}

/// The visible part of the document.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct View {
    /// The line of the first visible row.
    pub top: usize,
    /// The number of rows between `top` and the first visible row, which belongs to the blocks below
    /// `top` if this is not 0.
    skip: usize,
    pub left: usize,
    pub rows: usize,
    pub cells: usize,
    /// The heights of the blocks below the lines.
    heights: Heights,
}

/// A view before and after the list above the minibuffer has covered its last rows.
#[derive(Clone, Debug)]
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
        let known = covered.take().filter(is_known);
        let rest = known.map_or_else(
            || {
                let row = self.heights.row(line);
                let last = if self.is_shown(line) { (row + 1).saturating_sub(rows) } else { 0 };
                let mut rest = Self { rows, ..self.clone() };
                rest.show(self.first().max(last));
                rest
            },
            |old| old.rest,
        );
        let whole = std::mem::replace(self, rest);
        *covered = (count > 0).then(|| Covered { whole, rest: self.clone() });
    }

    /// Returns to the view before [`View::cover`]. If the user has scrolled in the meantime, the text
    /// stays where it is.
    pub fn uncover(&mut self, covered: &mut Option<Covered>) {
        let Some(Covered { whole, rest }) = covered else { return };
        if self != rest {
            *whole = Self { rows: whole.rows, ..self.clone() };
            *rest = self.clone();
        }
        *self = whole.clone();
    }

    /// Returns the number of rows above the visible ones.
    pub fn first(&self) -> usize {
        self.heights.row(self.top) + self.skip
    }

    fn show(&mut self, row: usize) {
        (self.top, self.skip) = self.heights.line(row);
    }

    /// Changes the heights of the blocks. The line of the cursor keeps its row, or the first visible
    /// line if the cursor is not visible.
    pub fn set_heights(&mut self, heights: Heights, document: &Document) {
        if heights == self.heights {
            return;
        }
        if self.fits(&heights, document.text()) {
            self.heights = heights;
            return;
        }
        let line = document.text().place(document.selections().primary().head).line;
        let line = if self.is_shown(line) { line } else { self.top };
        self.keep(line, line, heights);
    }

    /// Whether the first row is visible, and all rows would be with other heights.
    fn fits(&self, heights: &Heights, text: &Text) -> bool {
        self.first() == 0 && heights.row(text.line_count()) <= self.rows
    }

    /// Changes the heights of the blocks, and scrolls so that the line `new` has the row that the line
    /// `old` had before.
    fn keep(&mut self, old: usize, new: usize, heights: Heights) {
        let (first, row) = (self.first(), self.heights.row(old));
        // The rows of a block can be visible without the line above them.
        let (above, skip) = (row.saturating_sub(first), first.saturating_sub(row));
        self.heights = heights;
        let row = self.heights.row(new) + skip.min(self.heights.below(new));
        self.show(row.saturating_sub(above));
    }

    /// Returns a view of the same lines with another horizontal position and width.
    pub fn sized(&self, left: usize, cells: usize) -> Self {
        Self { left, cells, ..self.clone() }
    }

    /// Returns to the scroll position of an earlier view of the same document.
    pub fn restore(&mut self, earlier: &Self, text: &Text) {
        self.top = earlier.top.min(text.line_count() - 1);
        self.skip = earlier.skip.min(self.heights.below(self.top));
        self.left = earlier.left;
    }

    /// Whether the row of a line is visible, without the blocks below it.
    fn is_shown(&self, line: usize) -> bool {
        self.shown().contains(&self.heights.row(line))
    }

    /// Scrolls by the smallest distance that makes the cursor visible.
    pub fn follow(&mut self, document: &Document) {
        self.reveal(document.text(), document.selections().cursor());
    }

    /// Scrolls by the smallest distance that makes a position visible.
    pub fn reveal(&mut self, text: &Text, position: usize) {
        let Place { line, column } = text.place(position);
        let row = self.heights.row(line);
        let last_first = row.saturating_sub(self.rows.saturating_sub(1));
        self.show(self.first().clamp(last_first, row));
        let cell = cell(&text.line(line).unwrap_or_default(), column);
        let last_left = (cell + 1).saturating_sub(self.cells);
        self.left = self.left.clamp(last_left.min(cell), cell);
        if cell < self.cells {
            self.left = 0;
        }
    }

    /// Scrolls down so that the end of a line and of the blocks below it is visible, but the line of
    /// the cursor stays visible. Returns whether the view has scrolled.
    pub fn reveal_end(&mut self, line: usize, document: &Document) -> bool {
        let cursor = document.text().place(document.selections().primary().head).line;
        let (old, end) = (self.first(), self.heights.row(line + 1));
        let new = old.max(end.saturating_sub(self.rows).min(self.heights.row(cursor)));
        self.show(new);
        new != old
    }

    /// The number of rows in a scroll by a page, which keeps two rows visible.
    fn page(&self) -> usize {
        self.rows.saturating_sub(2).max(1)
    }

    /// Scrolls down by a page, up to the last page, and returns the motion that keeps the cursor in
    /// its row. On the last page, the motion ends at the last line.
    pub fn page_down(&mut self, document: &Document) -> Motion {
        let line = document.text().place(document.selections().primary().head).line;
        Motion::LinesDown(self.turn(self.page(), true, line, document.text()))
    }

    /// Scrolls up by a page, as `page_down` scrolls down.
    pub fn page_up(&mut self, document: &Document) -> Motion {
        let line = document.text().place(document.selections().primary().head).line;
        Motion::LinesUp(self.turn(self.page(), false, line, document.text()))
    }

    /// Scrolls by rows, but not over the last page, and returns how far a line has to move to keep
    /// its row.
    fn turn(&mut self, rows: usize, is_down: bool, line: usize, text: &Text) -> usize {
        let (first, row) = (self.first(), self.heights.row(line));
        if !is_down {
            self.show(first.saturating_sub(rows));
            let other = row.checked_sub(rows).map(|row| self.heights.line(row).0);
            return other.map_or(rows, |other| line - other).max(1);
        }
        let last = self.heights.row(text.line_count()).saturating_sub(self.rows);
        self.show((first + rows).min(last.max(first)));
        // The cursor cannot be in a block, so it moves to the line after the block.
        let (other, below) = self.heights.line(row + rows);
        (other + usize::from(below > 0) - line).max(1)
    }

    /// Scrolls by lines, by halves of a page or by pages, and returns how far the cursor has to move
    /// from its line. After a scroll by lines, this is the distance to the nearest visible line.
    pub fn scroll_with(
        &mut self,
        (by, is_down): (Scroll, bool),
        count: Option<usize>,
        line: usize,
        text: &Text,
    ) -> usize {
        let rows = match by {
            Scroll::HalfPage => count.unwrap_or(self.rows / 2).max(1),
            Scroll::Pages => self.page().saturating_mul(count.unwrap_or(1)),
            Scroll::Lines => {
                let rows = count.unwrap_or(1).cast_signed();
                self.scroll(if is_down { rows } else { -rows }, text);
                let shown = self.shown_lines(text);
                return line.abs_diff(line.clamp(shown.start, shown.end - 1));
            }
        };
        self.turn(rows, is_down, line, text)
    }

    /// Returns the visible lines, which are at least one.
    pub fn shown_lines(&self, text: &Text) -> Range<usize> {
        let Range { start, end } = self.lines_in(&self.shown());
        let start = start.min(text.last_line());
        start..end.clamp(start + 1, text.last_line() + 1)
    }

    /// Scrolls so that a line is at an edge or in the middle of the view.
    pub fn place(&mut self, line: usize, edge: Edge) {
        let above = match edge {
            Edge::Top => 0,
            Edge::Middle => self.rows.saturating_sub(1) / 2,
            Edge::Bottom => self.rows.saturating_sub(1),
        };
        self.show(self.heights.row(line).saturating_sub(above));
    }

    /// Scrolls to a cursor that is not visible, with a third of the rows above it.
    pub fn approach(&mut self, document: &Document) {
        let line = document.text().place(document.selections().cursor()).line;
        if !self.is_shown(line) {
            self.show(self.heights.row(line).saturating_sub(self.rows / 3));
        }
    }

    /// Scrolls after a change from `old` to `new`, so that the line of the cursor keeps its row, or
    /// the first visible line if the cursor is not visible. `cursor` is its position in `old`.
    /// A document that fits into the view stays whole.
    pub fn keep_row(&mut self, cursor: usize, change: &Change, old: &Text, new: &Text) {
        let moved = |line| new.place(change.map(old.line_start(line), Side::After)).line;
        let heights = self.heights.map(moved);
        if self.fits(&heights, new) {
            self.heights = heights;
            return;
        }
        let line = old.place(cursor).line;
        let line = if self.is_shown(line) { line } else { self.top };
        self.keep(line, moved(line), heights);
    }

    pub fn scroll(&mut self, rows: isize, text: &Text) {
        let last = self.heights.row(text.line_count()) - 1;
        self.show(self.first().saturating_add_signed(rows).min(last));
    }

    /// Returns the position at a row and a cell. In the row of a block, it is the end of the line
    /// above the block.
    pub fn position(&self, text: &Text, row: usize, cell: usize) -> usize {
        let (line, below) = self.heights.line(self.first() + row);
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

    /// Returns the row and the cell of a position, or `None` if its line is not visible.
    pub fn cell(&self, text: &Text, position: usize) -> Option<(usize, usize)> {
        let Place { line, column } = text.place(position);
        let row = self.heights.row(line).checked_sub(self.first())?;
        let row = Some(row).filter(|row| *row < self.rows)?;
        let cell = cell(&text.line(line)?, column).saturating_sub(self.left);
        Some((row, cell.min(self.cells - 1)))
    }

    /// Returns the range of the visible rows, which can end after the last row.
    pub fn shown(&self) -> Range<usize> {
        let first = self.first();
        first..first + self.rows
    }

    /// Returns the position of the visible part among all rows, for the mode line.
    pub fn part(&self, text: &Text) -> String {
        mode::part(self.first(), self.rows, self.heights.row(text.line_count()))
    }

    /// Returns the lines that a range of rows contains. Rows of blocks between them belong to the
    /// line above.
    pub fn lines_in(&self, rows: &Range<usize>) -> Range<usize> {
        if rows.is_empty() {
            return 0..0;
        }
        let (first, below) = self.heights.line(rows.start);
        let last = self.heights.line(rows.end - 1).0;
        first + usize::from(below > 0)..last + 1
    }

    /// Adds the rows of the blocks to the rows of the lines. `shown` is the range of both together.
    pub fn with_blocks(
        &self,
        shown: Range<usize>,
        lines: Vec<Row>,
        text: &Text,
        blocks: &Blocks,
        pictures: &AllPictures,
    ) -> Vec<Row> {
        let mut lines = lines.into_iter();
        let row = |row| match self.heights.line(row) {
            (_, 0) => lines.next(),
            (line, below) => blocks.row(text, line, below - 1, self.cells, pictures),
        };
        shown.map_while(row).collect()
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
        let current = text.place(document.selections().cursor()).line;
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
        for row in rows.iter_mut().filter(|row| !row.is_block) {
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
        let mut found: Vec<Found> = Vec::new();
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
                match found.last_mut().filter(|last| last.index == index) {
                    Some(last) => last.cells.end = cells.end,
                    None => found.push(Found { cells, index, is_current: current == Some(index) }),
                }
            }
            at = next;
        }
        found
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
        for (columns, color) in swatches(&content, spans) {
            let cells = cell(&content, columns.start)..cell(&content, columns.end);
            let cells = cells.start.max(shown.start)..cells.end.min(shown.end);
            if !cells.is_empty() {
                let cells = cells.start - self.left..cells.end - self.left;
                row.divide(cells.start);
                row.divide(cells.end);
                row.swatches.push(Swatch { cells, color });
            }
        }
        for cursor in document.selections().cursors() {
            if (start..=end).contains(&cursor) {
                let cell = cell(&content, cursor - start);
                if shown.contains(&cell) {
                    row.cursors.push(cell - self.left);
                }
            }
        }
        for selection in document.selections().iter() {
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

/// Returns the text of some pieces, with spaces between them.
pub fn joined(pieces: &[Piece]) -> String {
    let mut text = String::new();
    let mut at = 0;
    for piece in pieces {
        text.extend((at..piece.cell).map(|_| ' '));
        text.push_str(&piece.text);
        at = piece.cell.max(at) + length(&piece.text);
    }
    text
}

/// Returns the part of a string that is visible in a range of cells, with the cell where it starts
/// in the range. Tabs are spaces.
pub fn visible(text: &str, shown: &Range<usize>) -> Option<(usize, String)> {
    let (parts, _) = parts(text, shown, &[]);
    parts.into_iter().next().map(|part| (part.cell, part.text))
}

/// Returns the matches that start in one of the rows, in which they are marked.
pub fn found_in(rows: &[Row], matches: &[Range<usize>]) -> Vec<Range<usize>> {
    let mut indexes: Vec<usize> =
        rows.iter().flat_map(|row| row.found.iter().map(|found| found.index)).collect();
    indexes.dedup();
    indexes.into_iter().filter_map(|index| matches.get(index).cloned()).collect()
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
