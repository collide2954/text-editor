use std::ops::Range;

use text_editor_protocol::Project;
use text_editor_text::{Document, Lock, Motion, Place, Query, Selection, Selections, Text};

use crate::colors::Colors;
use crate::diff::DiffLine;
use crate::differences::Differences;
use crate::link::{Link, links_in};
use crate::mode::{self, ModeLine};
use crate::question::shown;
use crate::screen::{Row, View, width};

/// The width of a view of wrapped lines, which never scrolls sideways.
const UNLIMITED: usize = usize::MAX / 2;

/// The layout of a line that is wider than the pane.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Wrap {
    /// The line is cut off, and the view scrolls sideways to the cursor.
    #[default]
    Never,
    /// The line is wrapped between words. A word is split only if it is longer than a row.
    Words,
    /// The line is wrapped at any character, as in a terminal.
    Characters,
}

/// A read-only document in the pane below the file.
#[derive(Clone, Debug, Default)]
pub struct Documentation {
    name: String,
    language: &'static str,
    /// The text without the line breaks of the wrapping.
    text: Text,
    wrap: Wrap,
    /// The links to a line of a file. Their `cells` are positions in `text`.
    links: Vec<Link>,
    /// The width of the pane in cells, or 0 before the first layout, which wraps no line.
    width: usize,
    /// The positions in `document` of the line breaks of the wrapping.
    breaks: Vec<usize>,
    /// The positions in `text` where these line breaks are added.
    splits: Vec<usize>,
    /// The text with the line breaks of the wrapping, and the selections in it.
    pub document: Document,
    pub view: View,
    /// Whether the next frame scrolls to the cursor.
    pub follows: bool,
    /// Whether the mark is active, so that movements extend the selection.
    pub marking: bool,
}

fn locked(text: Text) -> Document {
    let mut document = Document::new(text);
    document.set_lock(Lock::All);
    document
}

/// Returns the range of the rest of the word at a position, or of the rest of the line if no word
/// follows in it.
pub fn rest_of_word(text: &Text, position: usize) -> Range<usize> {
    position..text.next_word(position).min(text.line_end(text.place(position).line))
}

/// The visible part of a read-only document, or of the completions of a prompt.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DocumentationPane {
    pub rows: Vec<Row>,
    /// The text beside each line in a list of completions, such as key bindings.
    pub details: Vec<String>,
    /// The cell where `details` starts.
    pub detail_cell: usize,
    pub chosen: Option<usize>,
    /// The changes of the selected code action, below the list.
    pub diff: Vec<DiffLine>,
    /// The row where `diff` starts.
    pub diff_row: usize,
    /// The height of the pane in rows.
    pub height: usize,
    pub mode: ModeLine,
    /// The description of the key that closes the pane.
    pub key_help: &'static str,
}

impl DocumentationPane {
    /// Returns the visible text of each row.
    pub fn lines(&self) -> Vec<String> {
        self.rows.iter().map(Row::text).collect()
    }
}

impl Documentation {
    /// Creates the `*help*` buffer with the documentation of a name.
    pub fn help(title: &str, text: &str) -> Self {
        let text = format!("{title}\n\n{text}");
        Self::new("*help*", "Help", Wrap::Words, text.trim())
    }

    /// Creates the `*trust*` buffer, which describes the question about a project.
    pub fn trust(Project { folder, has_subfolders }: &Project, program: &str) -> Self {
        let place = if *has_subfolders {
            "in this project and all of its subfolders"
        } else {
            "in this folder, but not in its subfolders"
        };
        let text = format!(
            "{}\n\n{program} can run code from the files {place}. A yes also applies to all other \
             language servers, to tests, and to the hooks and filters of Git.\n\nAfter a no, you can \
             still read and edit the files.",
            shown(folder)
        );
        Self::new("*trust*", "Trust", Wrap::Words, &text)
    }

    /// Creates the `*Completions*` buffer with the completions of a prompt.
    pub fn completions(text: &str) -> Self {
        Self::new("*Completions*", "Completions", Wrap::Words, text)
    }

    /// Creates the preview of a file.
    pub fn preview(name: &str, text: &str) -> Self {
        Self::new(name, "Preview", Wrap::Never, text)
    }

    /// Creates the text of the scrollback and the screen of the terminal, with the cursor at its
    /// end.
    pub fn output(text: &str) -> Self {
        let mut output = Self::new("*terminal*", "Terminal text", Wrap::Characters, text);
        output.document.move_to(Motion::End, false);
        Self { links: links_in(text), ..output }
    }

    fn new(name: &str, language: &'static str, wrap: Wrap, text: &str) -> Self {
        let text = Text::from(text);
        let document = locked(text.clone());
        Self { name: name.into(), language, wrap, text, document, ..Self::default() }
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

    /// Sets the size of the pane. Another width wraps the lines again, and the selections stay on
    /// their text.
    pub fn fit(&mut self, width: usize, height: usize) {
        self.follows |= (self.width, self.view.rows) != (width, height);
        if self.width != width {
            self.width = width;
            self.lay_out();
        }
        let cells = if self.wrap == Wrap::Never { width.max(1) } else { UNLIMITED };
        (self.view.rows, self.view.cells) = (height, cells);
        if std::mem::take(&mut self.follows) {
            self.view.follow(&self.document);
        }
        self.scroll(0);
    }

    /// Scrolls the view, up to the last page.
    pub fn scroll(&mut self, lines: isize) {
        let last = self.document.text().line_count().saturating_sub(self.view.rows);
        self.view.top = self.view.top.saturating_add_signed(lines).min(last);
    }

    /// Whether the view shows the last page.
    pub fn is_at_end(&self) -> bool {
        self.view.top + self.view.rows >= self.document.text().line_count()
    }

    /// Returns the position in `document` at a row and a cell of the pane.
    pub fn position(&self, row: usize, cell: usize) -> usize {
        self.view.position(self.document.text(), row, cell)
    }

    /// Returns the position in `document` of a line and a column of the text.
    pub fn position_of(&self, place: Place) -> usize {
        self.laid(self.text.position(place))
    }

    /// Returns the matches of a query as ranges in `document`. A match can continue in the next row,
    /// because the query does not see the line breaks of the wrapping.
    pub fn find(&self, query: &Query) -> Vec<Range<usize>> {
        query.find(&self.text).iter().map(|found| self.laid_range(found)).collect()
    }

    /// Returns the rest of the word at a position in `document`, without the line breaks of the
    /// wrapping, and its range in `document`.
    pub fn rest_of_word(&self, position: usize) -> (String, Range<usize>) {
        let word = rest_of_word(&self.text, self.source(position));
        (self.text.slice(word.clone()), self.laid(word.start)..self.laid(word.end))
    }

    /// Adds the matches of a search, as ranges in `document`, to the rows of the pane.
    pub fn mark_found(&self, rows: &mut [Row], matches: &[Range<usize>], current: Option<usize>) {
        self.view.mark_found(rows, self.document.text(), matches, current);
        if self.wrap != Wrap::Never {
            for found in rows.iter_mut().flat_map(|row| &mut row.found) {
                found.cells.end = found.cells.end.min(self.width);
            }
        }
    }

    /// Moves the cursors. The start and the end of a line are those of its row, but characters and
    /// words ignore the wrapping.
    pub fn move_to(&mut self, motion: Motion, extend: bool) {
        match motion {
            Motion::Left | Motion::Right | Motion::WordLeft | Motion::WordRight => {
                let mut source = self.source_document();
                source.move_to(motion, extend);
                self.select_source(source.selections());
            }
            _ => self.document.move_to(motion, extend),
        }
    }

    /// Returns the selected text, or the lines of the cursors if nothing is selected. It does not
    /// have the line breaks of the wrapping.
    pub fn copy(&self) -> String {
        self.source_document().copy()
    }

    pub fn pane(&self, is_active: bool) -> DocumentationPane {
        let (height, text) = (self.view.rows, self.document.text());
        let place = self.text.place(self.source(self.document.selections().primary().head));
        let mode = ModeLine {
            part: mode::part(self.view.top, height, text.line_count()),
            place: Some((place.line + 1, place.column + 1)),
            is_active,
            ..self.mode()
        };
        let rows = self.rows();
        let key_help = "q closes it";
        DocumentationPane { rows, height, mode, key_help, ..DocumentationPane::default() }
    }

    fn rows(&self) -> Vec<Row> {
        let (view, document) = (&self.view, &self.document);
        let differences = Differences::default();
        let mut rows = view.rows(view.lines(), document, &Colors::default(), &[], &differences);
        self.mark_links(&mut rows);
        if self.wrap != Wrap::Never {
            // Spaces after the last word of a row can go beyond the edge of the pane.
            for row in &mut rows {
                for cursor in &mut row.cursors {
                    *cursor = (*cursor).min(self.width.saturating_sub(1));
                }
                for cells in row.selected.iter_mut().chain(&mut row.links) {
                    cells.end = cells.end.min(self.width);
                }
            }
        }
        rows
    }

    /// Adds the cells of the links to the rows. A link can continue in the next row.
    fn mark_links(&self, rows: &mut [Row]) {
        let shown = self.document.text();
        for row in rows {
            let line = row.line - 1;
            let end = self.source(shown.line_end(line));
            let links = self.links_after(self.source(shown.line_start(line)));
            let links = links.iter().take_while(|link| link.cells.start < end);
            let cells = |link: &Link| self.view.covered(shown, line, &self.laid_range(&link.cells));
            row.links.extend(links.filter_map(cells));
        }
    }

    /// Returns the link at a row and a cell of the pane. The cell directly after a link belongs to it,
    /// because a click on the right half of a character has the next cell.
    pub fn link_in_pane(&self, row: usize, cell: usize) -> Option<Link> {
        let rows = self.rows();
        let mut links = rows.get(row)?.links.iter();
        links.find(|cells| (cells.start..=cells.end).contains(&cell))?;
        self.link_at(self.position(row, cell))
    }

    /// Returns the link at a position in `document`, or directly before it.
    fn link_at(&self, position: usize) -> Option<Link> {
        let at = self.source(position);
        self.links_after(at).first().filter(|link| link.cells.start <= at).cloned()
    }

    /// Returns the link at the cursor, or else the first one in the line of the cursor.
    pub fn link_here(&self) -> Option<Link> {
        let head = self.document.selections().primary().head;
        let line = self.text.place(self.source(head)).line;
        let first = self.links_after(self.text.line_start(line)).first();
        let first = first.filter(|link| link.cells.start < self.text.line_end(line));
        self.link_at(head).or_else(|| first.cloned())
    }

    /// Returns the links that end at a position in `text` or after it.
    fn links_after(&self, position: usize) -> &[Link] {
        &self.links[self.links.partition_point(|link| link.cells.end < position)..]
    }

    /// Updates `document` and `breaks` after a change of the width.
    fn lay_out(&mut self) {
        let selections = self.source_selections();
        self.breaks.clear();
        self.splits.clear();
        let mut laid = String::new();
        let mut at = 0;
        for (index, line) in self.text.to_string().split('\n').enumerate() {
            if index > 0 {
                laid.push('\n');
                at += 1;
            }
            let mut starts = self.row_starts(line).into_iter().peekable();
            for (column, character) in line.chars().enumerate() {
                if starts.next_if_eq(&column).is_some() {
                    self.splits.push(at - self.breaks.len());
                    self.breaks.push(at);
                    laid.push('\n');
                    at += 1;
                }
                laid.push(character);
                at += 1;
            }
        }
        self.document = locked(Text::from(laid.as_str()));
        self.select_source(&selections);
    }

    /// Returns the columns of a line where its rows start, except the first one.
    fn row_starts(&self, line: &str) -> Vec<usize> {
        let mut starts = Vec::new();
        let room = match self.wrap {
            Wrap::Never => return starts,
            // The last cell of a row is free, for the cursor at the end of the row.
            Wrap::Words => self.width.saturating_sub(1),
            Wrap::Characters => self.width,
        };
        let room = room.max(1);
        // The width of the row in cells, and the start and the width of its last word.
        let (mut used, mut word, mut word_cells) = (0, 0, 0);
        for (column, character) in line.chars().enumerate() {
            let cells = width(character, used);
            if self.wrap == Wrap::Words && matches!(character, ' ' | '\t') {
                used += cells;
                (word, word_cells) = (column + 1, 0);
                continue;
            }
            if used + cells > room && used > word_cells {
                starts.push(word);
                used = word_cells;
            }
            if used + cells > room && used > 0 {
                starts.push(column);
                (used, word, word_cells) = (0, column, 0);
            }
            used += cells;
            word_cells += cells;
        }
        starts
    }

    /// Converts a position in `document` to one in `text`.
    fn source(&self, position: usize) -> usize {
        position - self.breaks.partition_point(|line_break| *line_break < position)
    }

    /// Converts a position in `text` to one in `document`.
    fn laid(&self, position: usize) -> usize {
        position + self.splits.partition_point(|split| *split <= position)
    }

    /// Converts a range in `text` that is not empty to one in `document`.
    fn laid_range(&self, range: &Range<usize>) -> Range<usize> {
        self.laid(range.start)..self.laid(range.end - 1) + 1
    }

    /// Returns `text` with the selections.
    fn source_document(&self) -> Document {
        let mut document = Document::new(self.text.clone());
        document.select(&self.source_selections());
        document
    }

    /// Selects ranges of `text`.
    fn select_source(&mut self, selections: &Selections) {
        let selections = selections.map(|Selection { anchor, head }| Selection {
            anchor: self.laid(anchor),
            head: self.laid(head),
        });
        self.document.select(&selections);
    }

    /// Returns the selections as ranges of `text`.
    pub fn source_selections(&self) -> Selections {
        self.document.selections().map(|Selection { anchor, head }| Selection {
            anchor: self.source(anchor),
            head: self.source(head),
        })
    }
}
