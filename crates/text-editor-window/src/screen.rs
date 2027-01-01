use std::borrow::Cow;
use std::ops::Range;

use text_editor_interface::text::widths;
pub use text_editor_interface::text::{cut, moves_text};
use text_editor_plugin::Rgb;
use text_editor_plugin::keys::{Cursor, Edge, Scroll};
use text_editor_protocol::{Fault, Kind, Span};
use text_editor_text::{Change, Document, Motion, Place, Selection, Side, Text};
use unicode_segmentation::UnicodeSegmentation;

use crate::blocks::Blocks;
use crate::buttons::RowButton;
use crate::colors::{self, Colors};
use crate::completion::ListPane;
use crate::conflicts::Version;
use crate::differences::{Differences, Novelty};
use crate::documentation::DocumentationPane;
use crate::heights::{Heights, Spot};
use crate::listing::{Piece, RowIcon};
use crate::mode::{self, ModeLine};
use crate::moves::Moves;
use crate::panes::{Layout, PaneId};
use crate::picture::{Gap, Picture, PictureRow};
use crate::plugin_view::AllPictures;
use crate::swatch::{Swatch, swatches};
use crate::terminal::TerminalPane;
use crate::wrapping::Wrap;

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

/// The cells for the line numbers. A file with more lines gets more cells.
pub const DIGITS: usize = 5;

/// The number beside a row.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Number {
    /// The number of the line in this document.
    #[default]
    Line,
    /// The number of the line in the file that it comes from.
    Other(usize),
    Hidden,
}

/// A visible row of a line of the document or of a block below it, measured in cells.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Row {
    /// The line number, counted from 1.
    pub line: usize,
    pub number: Number,
    /// The column of the line where the row starts, which is 0 except in a wrapped line.
    pub start: usize,
    /// The column where the next row of a wrapped line starts, or `None` in its last row.
    pub next: Option<usize>,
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
    /// The cells of the old texts in a replacement.
    pub struck: Vec<Range<usize>>,
    /// The new texts of a replacement, each after its old text.
    pub added: Vec<Part>,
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
    /// The areas of the pictures that are still loading.
    pub gaps: Vec<Gap>,
    /// The button of a plugin after the end of the line.
    pub button: Option<RowButton>,
}

impl Row {
    /// Returns the positions of the row in the text, without the line break at its end.
    pub fn range(&self, text: &Text) -> Range<usize> {
        let start = text.line_start(self.line - 1);
        let end = self.next.map_or_else(|| text.line_end(self.line - 1), |next| start + next);
        start + self.start..end
    }

    /// Whether a position is in the row with this range. The position after a wrapped row belongs to the
    /// next one.
    fn has(&self, range: &Range<usize>, position: usize) -> bool {
        range.contains(&position) || self.next.is_none() && position == range.end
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

    /// Shows pieces in place of the parts. Each color value is a piece of its own, as with parts.
    pub fn show_pieces(&mut self, pieces: Vec<Piece>) {
        self.parts.clear();
        self.pieces = pieces;
        for at in 0..self.swatches.len() {
            let Range { start, end } = self.swatches[at].cells;
            self.divide(start);
            self.divide(end);
        }
    }

    /// Divides the part or the piece around a cell, so that another one starts there.
    fn divide(&mut self, cell: usize) {
        let parts = self.parts.iter_mut().enumerate();
        let mut parts = parts.map(|(index, part)| (index, split(part.cell, &mut part.text, cell)));
        if let Some((index, Some(text))) = parts.find(|(_, rest)| rest.is_some()) {
            let kind = self.parts[index].kind;
            self.parts.insert(index + 1, Part { cell, text, kind });
        }
        let pieces = self.pieces.iter_mut().enumerate();
        let mut pieces =
            pieces.map(|(index, piece)| (index, split(piece.cell, &mut piece.text, cell)));
        if let Some((index, Some(text))) = pieces.find(|(_, rest)| rest.is_some()) {
            let tone = self.pieces[index].tone;
            self.pieces.insert(index + 1, Piece { cell, text, tone });
        }
    }

    /// Returns the first cell of each part, piece and cursor in the row.
    fn starts(&mut self) -> impl Iterator<Item = &mut usize> {
        let parts = self.parts.iter_mut().chain(&mut self.added).map(|part| &mut part.cell);
        let pieces = self.pieces.iter_mut().map(|piece| &mut piece.cell);
        let button = self.button.iter_mut().map(|button| &mut button.cell);
        let icon = self.icon.iter_mut().map(|icon| &mut icon.cell);
        parts.chain(pieces).chain(button).chain(icon).chain(&mut self.cursors)
    }

    /// Returns the cells of all marks in the row.
    fn marks(&mut self) -> impl Iterator<Item = &mut Range<usize>> {
        let found = self.found.iter_mut().map(|found| &mut found.cells);
        let faults = self.faults.iter_mut().map(|mark| &mut mark.cells);
        let swatches = self.swatches.iter_mut().map(|swatch| &mut swatch.cells);
        let others = self.selected.iter_mut().chain(&mut self.links).chain(&mut self.brackets);
        found.chain(faults).chain(swatches).chain(others).chain(&mut self.struck)
    }

    /// Strikes out the matches of a replacement, and inserts the new text of each one after it. `new`
    /// returns the text for the index of a match, unless the match ends in another row. The row then has
    /// at most `room` cells, and the current match stays visible.
    pub fn show_replaced(&mut self, room: usize, new: impl Fn(usize) -> Option<String>) {
        for index in 0..self.found.len() {
            let Range { start, end } = self.found[index].cells;
            self.divide(start);
            self.divide(end);
            self.struck.push(start..end);
            let text = new(self.found[index].index).unwrap_or_default();
            let width = length(&text);
            let moved = end..self.column_after(end, width);
            self.starts().filter(|cell| moved.contains(cell)).for_each(|cell| *cell += width);
            for cells in self.marks().filter(|cells| cells.end > end) {
                cells.start += if cells.start >= end { width } else { 0 };
                cells.end += width;
            }
            self.found[index].cells.end += width;
            if width > 0 {
                self.added.push(Part { cell: end, text, kind: None });
            }
        }
        let current = self.found.iter().find(|found| found.is_current);
        let hidden =
            current.map_or(0, |found| found.cells.end.saturating_sub(room).min(found.cells.start));
        self.keep(hidden..hidden + room);
    }

    /// Returns the start of the first column of a listing that can stay at its place when a string of
    /// this width is inserted at a cell.
    fn column_after(&self, cell: usize, width: usize) -> usize {
        let mut end = cell;
        for piece in &self.pieces {
            if piece.cell > end + width {
                return piece.cell;
            }
            end = end.max(piece.cell + length(&piece.text));
        }
        usize::MAX
    }

    /// Keeps only these cells of the row, and moves them to its start.
    fn keep(&mut self, cells: Range<usize>) {
        let Range { start, end } = cells;
        let texts = self.parts.iter().chain(&self.added).map(|part| (part.cell, &part.text));
        let is_cut = texts.fold([false; 2], |[left, right], (cell, text)| {
            [left || cell < start, right || cell + length(text) > end]
        });
        for (own, new) in self.fringe.is_cut.iter_mut().zip(is_cut) {
            *own |= new;
        }
        for cell in [start, end] {
            self.divide(cell);
            let added = self.added.iter_mut().enumerate();
            let mut added =
                added.map(|(index, part)| (index, split(part.cell, &mut part.text, cell)));
            if let Some((index, Some(text))) = added.find(|(_, rest)| rest.is_some()) {
                self.added.insert(index + 1, Part { cell, text, kind: None });
            }
        }
        self.parts.retain(|part| cells.contains(&part.cell));
        self.added.retain(|part| cells.contains(&part.cell));
        self.pieces.retain(|piece| cells.contains(&piece.cell));
        self.cursors.retain(|cell| (start..=end).contains(cell));
        self.icon = self.icon.filter(|icon| cells.contains(&icon.cell));
        self.button = self.button.take().filter(|button| cells.contains(&button.cell));
        self.starts().for_each(|cell| *cell -= start);
        for own in self.marks() {
            *own = own.start.clamp(start, end) - start..own.end.clamp(start, end) - start;
        }
        self.found.retain(|found| !found.cells.is_empty());
        self.faults.retain(|mark| !mark.cells.is_empty());
        self.swatches.retain(|swatch| !swatch.cells.is_empty());
        for marks in [&mut self.selected, &mut self.links, &mut self.brackets, &mut self.struck] {
            marks.retain(|cells| !cells.is_empty());
        }
    }

    /// Replaces the characters in these cells with spaces.
    pub fn clear(&mut self, cells: &Range<usize>) {
        let pieces = self.pieces.iter_mut().map(|piece| (piece.cell, &mut piece.text));
        let parts = self.parts.iter_mut().map(|part| (part.cell, &mut part.text));
        for (at, text) in pieces.chain(parts) {
            *text = with_cells(text, at).fold(String::new(), |mut text, (character, own)| {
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

/// A pane with a file that does not have the last keyboard focus.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FilePane {
    pub pane: PaneId,
    /// The visible rows. While the pane below all others slides, more rows follow.
    pub rows: Vec<Row>,
    /// The number of rows above the visible ones.
    pub top: usize,
    /// Whether the rows are a listing, which is drawn without line numbers and fringes.
    pub is_listing: bool,
    /// The cells that the largest line number needs beyond the [`DIGITS`] usual ones.
    pub more_digits: usize,
    pub mode: ModeLine,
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
    /// The pane of the current file, to which the next fields belong.
    pub pane: PaneId,
    pub rows: Vec<Row>,
    /// The number of rows above the visible ones.
    pub top: usize,
    /// The rows above and below the visible ones, for a smooth scroll of the text.
    pub above: Vec<Row>,
    pub below: Vec<Row>,
    /// Whether the rows are a listing, which is drawn without line numbers and fringes.
    pub is_listing: bool,
    /// The cells that the largest line number needs beyond the [`DIGITS`] usual ones.
    pub more_digits: usize,
    pub mode: ModeLine,
    /// The other panes with a file.
    pub others: Vec<FilePane>,
    /// The areas of all panes.
    pub layout: Layout,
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
    /// The rows above the minibuffer, with the keys that can follow or the first lines of a long
    /// question or message. The rows of the pane above them, or else those of the file, leave out as
    /// many rows.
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
    /// Returns the text of the minibuffer and of the rows above it on one line, such as a question or a
    /// message that is too long for one row.
    pub fn minibuffer(&self) -> String {
        let above = self.guide.iter().map(Row::text);
        above.chain([self.bottom.clone()]).collect::<Vec<_>>().join(" ")
    }

    /// Returns the pictures in all rows. A picture appears once for each of its rows.
    pub fn pictures(&self) -> impl Iterator<Item = &Picture> {
        let covering = self.documentation.iter().flat_map(|pane| &pane.rows);
        let leaving = self.leaving.iter().flat_map(|pane| match pane {
            Pane::Documentation(pane) => &pane.rows[..],
            Pane::Terminal(_) => &[],
        });
        let rows = self.above.iter().chain(&self.rows).chain(&self.below);
        let rows = rows.chain(self.others.iter().flat_map(|pane| &pane.rows));
        let rows = rows.chain(covering).chain(leaving);
        rows.flat_map(|row| &row.pictures).map(|row| &row.picture)
    }
}

/// The visible part of the document.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct View {
    /// The line of the first visible row.
    pub top: usize,
    /// The number of rows between the first row of `top` and the first visible row. These are rows of
    /// the wrapped line and of the blocks below it.
    skip: usize,
    pub left: usize,
    pub rows: usize,
    pub cells: usize,
    /// The rows of the lines and of the blocks below them.
    heights: Heights,
}

/// A row of the text.
#[derive(Clone, Copy, Debug)]
struct TextRow {
    line: usize,
    /// The number of rows of the same line above it.
    index: usize,
    /// The position of its first character.
    start: usize,
    /// The start of the next row of a wrapped line, or the end of the line.
    end: usize,
    /// Whether the line continues in the next row.
    goes_on: bool,
}

/// A row that keeps its place while other rows change.
#[derive(Clone, Copy, Debug)]
struct Anchor {
    /// A position in the row, or in the last row above the blocks.
    position: usize,
    /// The number of rows from that row to the first visible one, which is in a block.
    skip: usize,
    /// The number of visible rows above it.
    above: usize,
}

/// A view before and after the list above the minibuffer has covered its last rows.
#[derive(Clone, Debug)]
pub struct Covered {
    whole: View,
    rest: View,
}

impl TextRow {
    /// Returns the position, or the last one of the row. In a wrapped line, this is before the last
    /// character, because the position after it belongs to the next row.
    fn within(&self, text: &Text, position: usize) -> usize {
        if self.goes_on && position >= self.end {
            text.previous_character(self.end)
        } else {
            position
        }
    }

    /// Returns the start of the row. In the first row of a line, this is its first letter, unless the
    /// cursor is already there.
    fn start_from(&self, text: &Text, head: usize) -> usize {
        let letter = text.first_letter(self.line);
        if self.index == 0 && head != letter && letter < self.end { letter } else { self.start }
    }
}

impl View {
    /// Leaves out the last `count` rows. The view scrolls only if the row of the cursor would no
    /// longer be visible.
    pub fn cover(&mut self, count: usize, document: &Document, covered: &mut Option<Covered>) {
        let rows = self.rows.saturating_sub(count).max(1);
        let is_known = |old: &Covered| old.whole == *self && old.rest.rows == rows;
        let known = covered.take().filter(is_known);
        let rest = known.map_or_else(
            || {
                let row = self.row_of(document.text(), document.selections().primary().head);
                let is_shown = self.shown().contains(&row);
                let last = if is_shown { (row + 1).saturating_sub(rows) } else { 0 };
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

    /// Keeps the text in its place after the list above the minibuffer closes. After a click, it would
    /// otherwise move away under the mouse.
    pub fn keep(&self, covered: &mut Option<Covered>) {
        if let Some(Covered { whole, rest }) = covered {
            *whole = Self { rows: whole.rows, ..self.clone() };
            *rest = self.clone();
        }
    }

    /// Returns the number of rows above the visible ones.
    pub fn first(&self) -> usize {
        self.heights.row(self.top) + self.skip
    }

    /// Returns the position at the start of the first visible row.
    pub fn start(&self, text: &Text) -> usize {
        match self.heights.spot(self.first()) {
            Spot::Text { line, row } if line < text.line_count() => {
                self.text_row(text, line, row).start
            }
            spot => text.line_start(spot.line().min(text.line_count() - 1)),
        }
    }

    /// Scrolls so that a row is the first visible one.
    pub fn show(&mut self, row: usize) {
        self.top = self.heights.spot(row).line();
        self.skip = row - self.heights.row(self.top);
    }

    /// Returns the rule by which the lines are wrapped, or `None` if the view scrolls sideways.
    pub fn wrap(&self) -> Option<Wrap> {
        self.heights.text.wrap()
    }

    /// Wraps the lines by another rule. The row of the cursor keeps its place, or the first visible one
    /// if the cursor is not visible.
    pub fn set_wrap(&mut self, wrap: Option<Wrap>, document: &Document) {
        if wrap == self.wrap() {
            return;
        }
        let mut heights = self.heights.clone();
        heights.wrap(wrap, document.text());
        self.set_heights(heights, document);
        self.left = 0;
    }

    /// Wraps all lines of a new document, without a scroll.
    pub fn wrap_again(&mut self, wrap: Option<Wrap>, text: &Text) {
        self.heights.wrap(wrap, text);
        self.clamp();
    }

    /// Fits the view to a new version of the whole text.
    pub fn renew(&mut self, wrap: Option<Wrap>, text: &Text) {
        self.top = self.top.min(text.line_count() - 1);
        self.wrap_again(wrap, text);
    }

    /// Changes the number of rows below the lines with a block. The row of the cursor keeps its place,
    /// or the first visible one if the cursor is not visible.
    pub fn set_blocks(&mut self, blocks: Vec<(usize, usize)>, document: &Document) {
        if blocks != self.heights.blocks {
            let heights = Heights { blocks, ..self.heights.clone() };
            self.set_heights(heights, document);
        }
    }

    fn set_heights(&mut self, heights: Heights, document: &Document) {
        let text = document.text();
        if self.fits(&heights, text) {
            self.heights = heights;
        } else {
            let anchor = self.anchor(text, document.selections().primary().head);
            self.settle(anchor, heights, text);
        }
    }

    /// Updates the rows after a change from `old` to `new`, without a scroll.
    pub fn follow_change(&mut self, change: &Change, old: &Text, new: &Text) {
        self.heights.follow(change, old, new);
        self.clamp();
    }

    /// Stays in the rows of the first visible line if it has fewer now.
    fn clamp(&mut self) {
        self.skip = self.skip.min(self.heights.height(self.top) - 1);
    }

    /// Whether the first row is visible, and all rows would be with other heights.
    fn fits(&self, heights: &Heights, text: &Text) -> bool {
        self.first() == 0 && heights.row(text.line_count()) <= self.rows
    }

    /// Returns the row of the cursor, or the first visible one if the cursor is not visible.
    fn anchor(&self, text: &Text, cursor: usize) -> Anchor {
        let first = self.first();
        if self.shows(text, cursor) {
            return Anchor { position: cursor, skip: 0, above: self.row_of(text, cursor) - first };
        }
        match self.heights.spot(first) {
            Spot::Text { line, row } => {
                Anchor { position: self.text_row(text, line, row).start, skip: 0, above: 0 }
            }
            // The rows of a block can be visible without the line above them.
            Spot::Block { line, row } => {
                Anchor { position: text.line_end(line), skip: row + 1, above: 0 }
            }
        }
    }

    /// Changes the heights, and scrolls so that the anchor has the same place as before.
    fn settle(&mut self, anchor: Anchor, heights: Heights, text: &Text) {
        self.heights = heights;
        let line = text.place(anchor.position).line;
        let below = self.heights.height(line) - self.heights.text.count(line);
        let row = self.row_of(text, anchor.position) + anchor.skip.min(below);
        self.show(row.saturating_sub(anchor.above));
    }

    /// Returns a view of the same lines with another horizontal position and width.
    pub fn sized(&self, left: usize, cells: usize) -> Self {
        Self { left, cells, ..self.clone() }
    }

    /// Returns to the scroll position of an earlier view of the same document.
    pub fn restore(&mut self, earlier: &Self, text: &Text) {
        self.top = earlier.top.min(text.line_count() - 1);
        self.skip = earlier.skip;
        self.clamp();
        self.left = earlier.left;
    }

    /// Returns a row of the text of a line.
    fn text_row(&self, text: &Text, line: usize, index: usize) -> TextRow {
        let starts = self.heights.text.starts(text, line);
        let first = text.line_start(line);
        let start = index.checked_sub(1).and_then(|before| starts.get(before));
        let next = starts.get(index).map(|column| first + column);
        TextRow {
            line,
            index,
            start: first + start.copied().unwrap_or(0),
            end: next.unwrap_or_else(|| text.line_end(line)),
            goes_on: next.is_some(),
        }
    }

    /// Returns the row of the text with a position.
    fn row_at(&self, text: &Text, position: usize) -> TextRow {
        let Place { line, column } = text.place(position);
        let starts = self.heights.text.starts(text, line);
        self.text_row(text, line, starts.partition_point(|start| *start <= column))
    }

    /// Returns the row of a position, counted from the first line.
    pub fn row_of(&self, text: &Text, position: usize) -> usize {
        let TextRow { line, index, .. } = self.row_at(text, position);
        self.heights.row(line) + index
    }

    /// Returns the line of a row, counted from the first line.
    pub fn line_of(&self, row: usize) -> usize {
        self.heights.spot(row).line()
    }

    /// Returns the number of all rows.
    pub fn row_count(&self, text: &Text) -> usize {
        self.heights.row(text.line_count())
    }

    /// Whether the row of a position is visible.
    pub fn shows(&self, text: &Text, position: usize) -> bool {
        self.shown().contains(&self.row_of(text, position))
    }

    /// Scrolls by the smallest distance that makes the cursor visible.
    pub fn follow(&mut self, document: &Document) {
        self.reveal(document.text(), document.selections().cursor());
    }

    /// Scrolls by the smallest distance that makes a position visible.
    pub fn reveal(&mut self, text: &Text, position: usize) {
        let own = self.row_at(text, position);
        let row = self.heights.row(own.line) + own.index;
        let last_first = row.saturating_sub(self.rows.saturating_sub(1));
        self.show(self.first().clamp(last_first, row));
        let cell = length(&text.slice(own.start..position.min(text.len())));
        let last_left = (cell + 1).saturating_sub(self.cells);
        self.left = self.left.clamp(last_left.min(cell), cell);
        if cell < self.cells || self.wrap().is_some() {
            self.left = 0;
        }
    }

    /// Scrolls down so that the end of a line and of the blocks below it is visible, but the row of
    /// the cursor stays visible. Returns whether the view has scrolled.
    pub fn reveal_end(&mut self, line: usize, document: &Document) -> bool {
        let cursor = self.row_of(document.text(), document.selections().primary().head);
        let (old, end) = (self.first(), self.heights.row(line + 1));
        let new = old.max(end.saturating_sub(self.rows).min(cursor));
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
        let head = document.selections().primary().head;
        Motion::LinesDown(self.turn(self.page(), true, head, document.text()))
    }

    /// Scrolls up by a page, as `page_down` scrolls down.
    pub fn page_up(&mut self, document: &Document) -> Motion {
        let head = document.selections().primary().head;
        Motion::LinesUp(self.turn(self.page(), false, head, document.text()))
    }

    /// Scrolls by rows, but not over the last page, and returns how many rows of the text a cursor has
    /// to move to keep its place.
    fn turn(&mut self, rows: usize, is_down: bool, head: usize, text: &Text) -> usize {
        let own = self.row_at(text, head);
        let (first, row) = (self.first(), self.heights.row(own.line) + own.index);
        let own = self.heights.text.row(own.line) + own.index;
        // The cursor cannot be in a block, so it moves to the line on the other side.
        let after = |spot| match spot {
            Spot::Text { line, row } => self.heights.text.row(line) + row,
            Spot::Block { line, .. } => self.heights.text.row(line + 1) - usize::from(!is_down),
        };
        if is_down {
            let moved = (after(self.heights.spot(row + rows)) - own).max(1);
            let last = self.row_count(text).saturating_sub(self.rows);
            self.show((first + rows).min(last.max(first)));
            return moved;
        }
        let other = row.checked_sub(rows).map(|row| after(self.heights.spot(row)));
        self.show(first.saturating_sub(rows));
        other.map_or(rows, |other| own - other).max(1)
    }

    /// Scrolls by rows, by halves of a page or by pages, and returns how many rows of the text a cursor
    /// has to move. After a scroll by rows, this is the distance to the nearest visible one.
    pub fn scroll_with(
        &mut self,
        (by, is_down): (Scroll, bool),
        count: Option<usize>,
        head: usize,
        text: &Text,
    ) -> usize {
        let rows = match by {
            Scroll::HalfPage => count.unwrap_or(self.rows / 2).max(1),
            Scroll::Pages => self.page().saturating_mul(count.unwrap_or(1)),
            Scroll::Lines => {
                let rows = count.unwrap_or(1).cast_signed();
                self.scroll(if is_down { rows } else { -rows }, text);
                let own = self.row_at(text, head);
                let own = self.heights.text.row(own.line) + own.index;
                let shown = self.shown_text(text);
                return own.abs_diff(own.clamp(shown.start, shown.end - 1));
            }
        };
        self.turn(rows, is_down, head, text)
    }

    /// Returns the visible lines, which are at least one.
    pub fn shown_lines(&self, text: &Text) -> Range<usize> {
        let Range { start, end } = self.shown_text(text);
        self.heights.text.line(start).0..self.heights.text.line(end - 1).0 + 1
    }

    /// Returns the visible lines without the first one if only its later rows are visible. They are at
    /// least one.
    pub fn whole_lines(&self, text: &Text) -> Range<usize> {
        let Range { start, end } = self.shown_lines(text);
        let is_cut = start + 1 < end && self.heights.row(start) < self.first();
        start + usize::from(is_cut)..end
    }

    /// Returns the visible rows of the text, counted without the blocks. They are at least one.
    fn shown_text(&self, text: &Text) -> Range<usize> {
        let rows = |spot| match spot {
            Spot::Text { line, row } => self.heights.text.row(line) + row,
            Spot::Block { line, .. } => self.heights.text.row(line + 1),
        };
        let Range { start, end } = self.shown();
        let count = self.heights.text.row(text.last_line() + 1);
        let start = rows(self.heights.spot(start)).min(count - 1);
        start..rows(self.heights.spot(end)).clamp(start + 1, count)
    }

    /// Scrolls so that the row of a position is at an edge or in the middle of the view.
    pub fn place(&mut self, text: &Text, position: usize, edge: Edge) {
        let above = match edge {
            Edge::Top => 0,
            Edge::Middle => self.rows.saturating_sub(1) / 2,
            Edge::Bottom => self.rows.saturating_sub(1),
        };
        self.show(self.row_of(text, position).saturating_sub(above));
    }

    /// Scrolls to a cursor that is not visible, with a third of the rows above it.
    pub fn approach(&mut self, document: &Document) {
        let row = self.row_of(document.text(), document.selections().cursor());
        if !self.shown().contains(&row) {
            self.show(row.saturating_sub(self.rows / 3));
        }
    }

    /// Scrolls after a change from `old` to `new`, so that the row of the cursor keeps its place, or
    /// the first visible row if the cursor is not visible. `cursor` is its position in `old`, and
    /// `other` is a view of the new document. A document that fits into the view stays whole.
    pub fn keep_row(
        &mut self,
        cursor: usize,
        change: &Change,
        [old, new]: [&Text; 2],
        other: &Self,
    ) {
        let heights = other.heights.clone();
        if self.fits(&heights, new) {
            self.heights = heights;
            return;
        }
        let anchor = self.anchor(old, cursor);
        let start = self.row_at(old, anchor.position).start;
        let position = change.map(start, Side::After);
        self.settle(Anchor { position, ..anchor }, heights, new);
    }

    pub fn scroll(&mut self, rows: isize, text: &Text) {
        let last = self.row_count(text) - 1;
        self.show(self.first().saturating_add_signed(rows).min(last));
    }

    /// Returns the position at a row and a cell. In the row of a block, it is the end of the line
    /// above the block.
    pub fn position(&self, text: &Text, row: usize, cell: usize) -> usize {
        let (line, row) = match self.heights.spot(self.first() + row) {
            Spot::Text { line, .. } if line >= text.line_count() => return text.len(),
            Spot::Text { line, row } => (line, row),
            Spot::Block { line, .. } => return text.line_end(line),
        };
        let own = self.text_row(text, line, row);
        let wanted = self.left + cell;
        let content = text.slice(own.start..own.end);
        let column = with_cells(&content, 0).take_while(|(_, Range { start, end })| {
            wanted >= *end || wanted > *start && wanted - start > end - wanted
        });
        own.within(text, own.start + column.count())
    }

    /// Returns the row and the cell of a position, or `None` if its row is not visible.
    pub fn cell(&self, text: &Text, position: usize) -> Option<(usize, usize)> {
        let row = self.row_of(text, position).checked_sub(self.first())?;
        let row = Some(row).filter(|row| *row < self.rows)?;
        let cell = self.cell_in_row(text, position).saturating_sub(self.left);
        Some((row, cell.min(self.cells - 1)))
    }

    /// Returns the distance of a position from the start of its row in cells.
    pub fn cell_in_row(&self, text: &Text, position: usize) -> usize {
        let start = self.row_at(text, position).start;
        length(&text.slice(start..position))
    }

    /// Returns the range of the visible rows, which can end after the last row.
    pub fn shown(&self) -> Range<usize> {
        let first = self.first();
        first..first + self.rows
    }

    /// Returns the position of the visible part among all rows, for the mode line.
    pub fn part(&self, text: &Text) -> String {
        mode::part(self.first(), self.rows, self.row_count(text))
    }

    /// Moves the cursors of the document of this view. A movement up or down, or to an end of the line,
    /// is by the rows of a wrapped line.
    pub fn move_to(&self, document: &mut Document, motion: Motion, extend: bool) {
        let by = match motion {
            _ if self.wrap().is_none() => return document.move_to(motion, extend),
            Motion::Up => (1, true),
            Motion::Down => (1, false),
            Motion::LinesUp(rows) => (rows, true),
            Motion::LinesDown(rows) => (rows, false),
            Motion::LineStart | Motion::LineEnd => {
                let text = document.text();
                let moved = document.selections().map(|Selection { anchor, head }| {
                    let row = self.row_at(text, head);
                    let head = if motion == Motion::LineEnd {
                        row.within(text, row.end)
                    } else {
                        row.start_from(text, head)
                    };
                    Selection { anchor: if extend { anchor } else { head }, head }
                });
                return document.select(&moved);
            }
            _ => return document.move_to(motion, extend),
        };
        let last = document.text().line_count() - 1;
        let cell = |text: &Text, head| self.cell_in_row(text, head);
        document.move_vertically(extend, cell, |text, head, cell| {
            let edge = if by.1 { 0 } else { text.len() };
            self.rows_away(text, head, by, (last, cell)).unwrap_or(edge)
        });
    }

    /// Returns the position at a cell of the row that is some rows above or below a position, or of
    /// the first or last one before `last`. Returns `None` if the position is in this row already.
    /// Blocks do not count, because the cursor cannot be in them.
    pub fn rows_away(
        &self,
        text: &Text,
        head: usize,
        (count, is_up): (usize, bool),
        (last, wanted): (usize, usize),
    ) -> Option<usize> {
        let rows = &self.heights.text;
        let own = self.row_at(text, head);
        let (own, end) = (rows.row(own.line) + own.index, rows.row(last + 1) - 1);
        if if is_up { own == 0 } else { own >= end } {
            return None;
        }
        let row =
            if is_up { own.saturating_sub(count) } else { own.saturating_add(count).min(end) };
        let (line, index) = rows.line(row);
        let row = self.text_row(text, line, index);
        let (mut at, mut position) = (0, row.start);
        for letter in text.slice(row.start..row.end).graphemes(true) {
            at = with_cells(letter, at).last().map_or(at, |(_, cells)| cells.end);
            if at > wanted {
                break;
            }
            position += letter.chars().count();
        }
        Some(row.within(text, position))
    }

    /// Returns the end of the text that `cut-to-end-of-line` cuts at a position. In a wrapped line, this
    /// is the end of the row.
    pub fn end_to_cut(&self, text: &Text, head: usize) -> usize {
        let row = self.row_at(text, head);
        if row.end == head { (head + 1).min(text.len()) } else { row.end }
    }

    /// Adds the rows of the blocks to the rows of the text. `shown` is the range of both together.
    pub fn with_blocks(
        &self,
        shown: Range<usize>,
        rows: Vec<Row>,
        text: &Text,
        blocks: &Blocks,
        pictures: &AllPictures,
    ) -> Vec<Row> {
        let mut rows = rows.into_iter();
        let row = |row| match self.heights.spot(row) {
            Spot::Text { .. } => rows.next(),
            Spot::Block { line, row } => blocks.row(text, line, row, self.cells, pictures),
        };
        shown.map_while(row).collect()
    }

    /// Returns the rows of the text in a range of rows, without their content. The range counts the rows
    /// of the text and of the blocks together.
    pub fn bare_rows(&self, text: &Text, shown: &Range<usize>) -> Vec<Row> {
        let mut rows: Vec<Row> = Vec::new();
        let mut starts = Vec::new();
        for row in shown.start..shown.end.min(self.row_count(text)) {
            let Spot::Text { line, row } = self.heights.spot(row) else { continue };
            if rows.last().is_none_or(|last| last.line != line + 1) {
                starts = self.heights.text.starts(text, line);
            }
            let start = row.checked_sub(1).and_then(|before| starts.get(before)).copied();
            let (start, next) = (start.unwrap_or(0), starts.get(row).copied());
            rows.push(Row { line: line + 1, start, next, ..Row::default() });
        }
        rows
    }

    /// Returns the rows of the text in a range of rows, as [`View::bare_rows`] does.
    pub fn rows(
        &self,
        shown: Range<usize>,
        document: &Document,
        colors: &Colors,
        faults: &[Fault],
        differences: &Differences,
    ) -> Vec<Row> {
        let text = document.text();
        let mut rows = self.bare_rows(text, &shown);
        let (Some(first), Some(last)) = (rows.first(), rows.last()) else { return rows };
        let (first, last) = (first.range(text).start, last.range(text).end);
        let faults = faults.iter().filter(|fault| fault.start <= last && fault.end >= first);
        let faults: Vec<_> = faults.collect();
        let cursor = document.selections().cursor();
        let mut content = (0, String::new(), Vec::new());
        for row in &mut rows {
            let line = row.line - 1;
            let spans = colors.line(line);
            if content.0 != row.line {
                let whole = text.line(line).unwrap_or_default();
                let swatches = swatches(&whole, spans);
                content = (row.line, whole, swatches);
            }
            let range = row.range(text);
            self.fill(row, &range, document, (&content.1, &content.2), spans);
            row.is_current = row.has(&range, cursor);
            let (novelty, is_after_deleted) = differences.line(line);
            row.fringe.novelty = novelty;
            row.fringe.is_after_deleted = is_after_deleted && row.start == 0;
            let is_last = row.next.is_none() && line + 1 == text.line_count();
            row.fringe.is_before_deleted = is_last && differences.line(line + 1).1;
            for fault in &faults {
                if row.has(&range, fault.start) {
                    row.fringe.has_error = row.fringe.has_error.max(Some(fault.is_error));
                }
                let marked = fault.start..fault.end.max(fault.start + 1);
                if let Some(cells) = self.covered(text, row, &marked) {
                    row.faults.push(Mark { cells, is_error: fault.is_error });
                }
            }
        }
        rows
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
            row.found = self.found(text, row, matches, current);
        }
    }

    /// Returns the visible cells of the matches in a row. It reads the row once, because a long
    /// line can have thousands of matches.
    fn found(
        &self,
        text: &Text,
        row: &Row,
        matches: &[Range<usize>],
        current: Option<usize>,
    ) -> Vec<Found> {
        let Range { start, end } = row.range(text);
        let mut index = matches.partition_point(|range| range.end <= start);
        if matches.get(index).is_none_or(|range| range.start > end) {
            return Vec::new();
        }
        let shown = self.left..self.left + self.cells;
        let mut found: Vec<Found> = Vec::new();
        let mut content: String = text.slice(start..end);
        if row.next.is_none() {
            // The line ending counts as one cell, as in a selection.
            content.push('\n');
        }
        for (position, (_, Range { start: at, end: next })) in
            (start..).zip(with_cells(&content, 0))
        {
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
        }
        found
    }

    /// Writes the content of a row. `range` is its part of the text, and `line` is the text of the whole
    /// line, with the columns of its color values.
    fn fill(
        &self,
        row: &mut Row,
        range: &Range<usize>,
        document: &Document,
        (line, colors): (&str, &[(Range<usize>, Rgb)]),
        spans: &[Span],
    ) {
        let text = document.text();
        let is_whole = row.start == 0 && row.next.is_none();
        let own = if is_whole { Cow::Borrowed(line) } else { text.slice(range.clone()).into() };
        let shown = self.left..self.left + self.cells;
        let (parts, goes_on) = parts(&own, row.start, &shown, spans);
        row.parts = parts;
        // The spaces at the end of a wrapped row can go beyond the edge.
        let is_wrapped = self.wrap().is_some();
        row.fringe.is_cut = [self.left > 0 && !own.is_empty(), goes_on && !is_wrapped];
        for (columns, color) in colors {
            let end = row.next.unwrap_or(usize::MAX);
            let columns = columns.start.max(row.start)..columns.end.min(end);
            if columns.is_empty() {
                continue;
            }
            let [from, to] = [columns.start, columns.end].map(|at| cell(&own, at - row.start));
            let cells = from.max(shown.start)..to.min(shown.end);
            if !cells.is_empty() {
                let cells = cells.start - self.left..cells.end - self.left;
                row.divide(cells.start);
                row.divide(cells.end);
                row.swatches.push(Swatch { cells, color: *color });
            }
        }
        for cursor in document.selections().cursors() {
            if row.has(range, cursor) {
                let cell = cell(&own, cursor - range.start);
                let cell = if is_wrapped { cell.min(shown.end - 1) } else { cell };
                if shown.contains(&cell) {
                    row.cursors.push(cell - self.left);
                }
            }
        }
        for selection in document.selections().iter() {
            row.selected.extend(self.covered(text, row, &selection.range()));
        }
    }

    /// Returns the visible cells of a row that a range covers. A line ending counts as one cell.
    pub fn covered(&self, text: &Text, row: &Row, range: &Range<usize>) -> Option<Range<usize>> {
        if range.is_empty() {
            return None;
        }
        let Range { start, end } = row.range(text);
        if range.start > end || range.end <= start {
            return None;
        }
        let content = text.slice(start..end);
        let from = cell(&content, range.start.saturating_sub(start));
        let has_line_end = row.next.is_none() && range.end > end;
        let to = cell(&content, range.end.min(end) - start) + usize::from(has_line_end);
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
    let (parts, _) = parts(text, 0, shown, &[]);
    parts.into_iter().next().map(|part| (part.cell, part.text))
}

/// Divides a string that starts at a cell, and returns its part from another cell on, if that is inside
/// the text.
fn split(start: usize, text: &mut String, cell: usize) -> Option<String> {
    if cell <= start {
        return None;
    }
    let before =
        with_cells(text, start).take_while(|(_, cells)| cells.is_empty() || cells.start < cell);
    let byte = before.map(|(character, _)| character.len_utf8()).sum();
    (byte < text.len()).then(|| text.split_off(byte))
}

/// Returns the matches that start in one of the rows, in which they are marked.
pub fn found_in(rows: &[Row], matches: &[Range<usize>]) -> Vec<Range<usize>> {
    let mut indexes: Vec<usize> =
        rows.iter().flat_map(|row| row.found.iter().map(|found| found.index)).collect();
    indexes.dedup();
    indexes.into_iter().filter_map(|index| matches.get(index).cloned()).collect()
}

/// Returns the characters of a string that starts at the cell `start` of its line, each with its
/// cells. The characters of one emoji have all their cells at the first one.
pub fn with_cells(text: &str, start: usize) -> impl Iterator<Item = (char, Range<usize>)> {
    widths(text).scan(start, |at, (character, width)| {
        let cells = *at..*at + if character == '\t' { TAB - *at % TAB } else { width };
        *at = cells.end;
        Some((character, cells))
    })
}

/// Returns the cell where a column of a line starts.
fn cell(line: &str, column: usize) -> usize {
    with_cells(line, 0).take(column).last().map_or(0, |(_, cells)| cells.end)
}

/// Returns the visible parts of a row that starts at a column of its line, and whether the row is cut
/// off on the right.
fn parts(row: &str, start: usize, shown: &Range<usize>, spans: &[Span]) -> (Vec<Part>, bool) {
    let mut parts: Vec<Part> = Vec::new();
    let (mut last, mut is_cut) = (0, false);
    for (column, (character, Range { start: at, end: next })) in (start..).zip(with_cells(row, 0)) {
        // An accent and the end of an emoji belong to the character before them.
        let is_joined = at == next;
        if at >= shown.end && !is_joined {
            return (parts, true);
        }
        if next > shown.start && !(is_joined && is_cut) {
            let kind = colors::at(spans, column);
            is_cut = at < shown.start;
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
        last = next;
    }
    (parts, last > shown.end)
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
    fn an_emoji_at_an_edge_is_drawn_whole_or_not_at_all() {
        let text = "ab\u{1f469}\u{200d}\u{1f680}cd\u{e9}e\u{301}";
        let shown = |cells: Range<usize>| visible(text, &cells).unwrap();
        assert_eq!(shown(0..4), (0, "ab\u{1f469}\u{200d}\u{1f680}".into()));
        assert_eq!(shown(0..3), (0, "ab\u{1f469}\u{200d}\u{1f680}".into()));
        assert_eq!(shown(2..5), (0, "\u{1f469}\u{200d}\u{1f680}c".into()));
        // Its second half is a space.
        assert_eq!(shown(3..6), (0, " cd".into()));
        // An accent in the last cell stays with its letter, and nothing is cut off.
        assert_eq!(shown(6..8), (0, "\u{e9}e\u{301}".into()));
        assert!(!parts(text, 0, &(0..8), &[]).1);
    }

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
