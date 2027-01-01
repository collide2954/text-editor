mod breaks;
mod highlights;

use std::ops::Range;

use breaks::Breaks;
use highlights::Highlights;
use text_editor_plugin::{PositionFormat, help};
use text_editor_protocol::{Form, Passage, Project, Span};
use text_editor_text::{Document, Lock, Motion, Place, Query, Selection, Selections, Text};

use crate::colors::Colors;
use crate::diff::DiffLine;
use crate::differences::Differences;
use crate::link::{Link, links_in};
use crate::mode::{self, ModeLine};
use crate::question::shown;
use crate::screen::{Covered, Row, View, found_in};
use crate::wrapping::{UNLIMITED, Wrap};

const GIT_OUTPUT: &str = "*git output*";

/// The layout of a line that is wider than the pane.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Layout {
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
    language: String,
    /// The text without the line breaks of the wrapping.
    text: Text,
    layout: Layout,
    highlights: Option<Box<Highlights>>,
    /// The links to a line of a file. Their `cells` are positions in `text`.
    links: Vec<Link>,
    /// The width of the pane in cells, or 0 before the first layout, which wraps no line.
    width: usize,
    /// Whether the pane is only as high as the text.
    is_fitted: bool,
    /// The line breaks of the wrapping, which `document` has and `text` does not have.
    breaks: Breaks,
    /// The text with the line breaks of the wrapping, and the selections in it.
    pub document: Document,
    pub view: View,
    covered: Option<Covered>,
    /// The first visible line after a click, which can be below the start of the last page.
    kept: usize,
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
    /// Creates the `*help*` buffer with the documentation of a name. The title is not repeated if it
    /// is the first line of the text.
    pub fn help(title: &str, text: &[Passage]) -> Self {
        let is_apart = !title.is_empty() && text.first().is_none_or(|first| first.text != title);
        let code = Passage { text: title.into(), form: Form::Code, names: Vec::new() };
        let mut lines: Vec<_> = is_apart.then_some(code).into_iter().collect();
        if is_apart && !text.is_empty() {
            lines.push(Passage::default());
        }
        lines.extend(text.iter().cloned());
        let text: Vec<_> = lines.iter().map(|line| line.text.as_str()).collect();
        Self {
            highlights: Some(Box::new(Highlights::new(&lines))),
            is_fitted: true,
            ..Self::new("*help*", "Help", Layout::Words, &text.join("\n"))
        }
    }

    /// Returns the pieces of code without highlights.
    pub fn code(&self) -> Vec<String> {
        self.highlights.as_ref().map_or_default(|highlights| highlights.code(&self.text))
    }

    /// Stores the highlights of each piece of code.
    pub fn color(&mut self, colors: Vec<Vec<Vec<Span>>>) {
        if let Some(highlights) = &mut self.highlights {
            highlights.color(colors);
            self.lay_out();
        }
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
        Self { is_fitted: true, ..Self::new("*trust*", "Trust", Layout::Words, &text) }
    }

    /// Creates the `*trust*` buffer for a question about the code of a plugin.
    pub fn rights(plugin: &str, rights: &[String]) -> Self {
        let line = |right: &String| format!("{right:<12}{}\n", help(right));
        let lines: String = rights.iter().map(line).collect();
        let text = format!("The {plugin} plugin needs:\n\n{lines}\nAfter a no, it does not start.");
        Self { is_fitted: true, ..Self::new("*trust*", "Trust", Layout::Words, &text) }
    }

    /// Creates the `*Completions*` buffer with the completions of a prompt.
    pub fn completions(text: &str) -> Self {
        Self::new("*Completions*", "Completions", Layout::Words, text)
    }

    /// Creates the preview of a file, or of a folder without code.
    pub fn preview(name: &str, text: &str, is_code: bool) -> Self {
        let preview = Self::new(name, "Preview", Layout::Never, text);
        let highlights = is_code.then(|| Box::new(Highlights::of_code(preview.text.line_count())));
        Self { highlights, ..preview }
    }

    /// Creates the text of the scrollback and the screen of the terminal, with the cursor at its
    /// end.
    pub fn output(text: &str, formats: &[PositionFormat]) -> Self {
        let mut output = Self::new("*terminal*", "Terminal text", Layout::Characters, text);
        output.document.move_to(Motion::End, false);
        Self { links: links_in(text, formats), ..output }
    }

    /// Creates the `*git output*` buffer.
    pub fn of_git(text: &str) -> Self {
        let output = Self::new(GIT_OUTPUT, "Git", Layout::Characters, text);
        Self { links: links_in(text, &[]), ..output }
    }

    pub fn is_of_git(&self) -> bool {
        self.name == GIT_OUTPUT
    }

    /// Creates a document with the lines of a plugin.
    pub fn of_lines(name: &str, text: &str) -> Self {
        Self::new(name, "", Layout::Never, text)
    }

    /// Replaces the text of a document that does not wrap its lines. The cursor moves to the line
    /// `line`, which then has the row that the old line had.
    pub fn replace(&mut self, text: &str, line: usize) {
        if self.text.to_string() == text {
            return;
        }
        let old = self.text.place(self.document.selections().primary().head);
        self.text = Text::from(text);
        self.document = locked(self.text.clone());
        let head = self.text.position(Place { line, ..old });
        self.document.select(&Selections::new(vec![Selection::cursor(head)]));
        self.view.top = (self.view.top + line).saturating_sub(old.line);
        self.marking = false;
        self.scroll(0);
    }

    /// Returns the line of the cursor.
    pub fn line(&self) -> usize {
        self.document.text().place(self.document.selections().primary().head).line
    }

    /// Moves the cursor in a document that does not wrap its lines, and scrolls to it at once.
    pub fn go_to(&mut self, place: Place) {
        let head = self.document.text().position(place);
        self.document.select(&Selections::new(vec![Selection::cursor(head)]));
        self.marking = false;
        self.view.follow(&self.document);
    }

    fn new(name: &str, language: &str, layout: Layout, text: &str) -> Self {
        let text = Text::from(text);
        let document = locked(text.clone());
        let (name, language) = (name.into(), language.into());
        Self { name, language, text, layout, document, ..Self::default() }
    }

    pub fn is_same(&self, other: &Self) -> bool {
        (&self.name, &self.text) == (&other.name, &other.text)
    }

    pub fn mode(&self) -> ModeLine {
        ModeLine {
            signs: mode::signs(false, true, false),
            name: self.name.clone(),
            language: self.language.clone(),
            ..ModeLine::default()
        }
    }

    /// Sets the size of the pane, which has at most `height` rows. Another width wraps the lines
    /// again, and the selections stay on their text.
    pub fn fit(&mut self, width: usize, height: usize) {
        self.fit_to(width, height, self.is_fitted);
    }

    /// Sets the size of the view to a pane with a fixed height.
    pub fn fill(&mut self, width: usize, height: usize) {
        self.fit_to(width, height, false);
    }

    fn fit_to(&mut self, width: usize, height: usize, is_fitted: bool) {
        self.view.uncover(&mut self.covered);
        let old = (self.width, self.view.rows);
        if self.width != width {
            self.width = width;
            self.lay_out();
        }
        let count = self.document.text().line_count();
        let height = if is_fitted { count.min(height) } else { height };
        self.follows |= old != (width, height);
        let cells = if self.layout == Layout::Never { width.max(1) } else { UNLIMITED };
        (self.view.rows, self.view.cells) = (height, cells);
        if std::mem::take(&mut self.follows) {
            self.view.follow(&self.document);
        }
        self.scroll(0);
    }

    /// Leaves out the last rows of the pane after [`Documentation::fit`]. A low pane becomes higher,
    /// so that one row stays visible.
    pub fn cover(&mut self, count: usize) {
        self.view.rows = self.view.rows.max(count + 1);
        self.view.cover(count, &self.document, &mut self.covered);
    }

    /// Keeps the text in its place after a click.
    pub fn keep_place(&mut self) {
        if self.covered.is_some() {
            self.view.keep(&mut self.covered);
            self.kept = self.view.top;
        }
    }

    /// Scrolls the view, up to the last page or to the place after a click.
    pub fn scroll(&mut self, lines: isize) {
        if lines != 0 {
            self.kept = 0;
        }
        let count = self.document.text().line_count();
        let last = count.saturating_sub(self.view.rows).max(self.kept.min(count - 1));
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

    /// Returns the visible matches of a query as ranges in `document`.
    pub fn find_shown(&self, query: &Query) -> Vec<Range<usize>> {
        let mut rows = self.view.bare_rows(self.document.text(), &self.view.shown());
        let found = self.find(query);
        self.mark_found(&mut rows, &found, None);
        found_in(&rows, &found)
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
        if self.layout != Layout::Never {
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
    pub fn copy(&self) -> Vec<String> {
        self.source_document().copy()
    }

    /// Returns the height of the pane.
    pub const fn rows(&self) -> usize {
        self.view.rows
    }

    pub fn pane(&self, is_active: bool) -> DocumentationPane {
        let (height, text) = (self.view.rows, self.document.text());
        let place = self.text.place(self.source(self.document.selections().cursor()));
        let mode = ModeLine {
            part: self.view.part(text),
            place: Some((place.line + 1, place.column + 1)),
            is_active,
            ..self.mode()
        };
        let rows = self.shown_rows();
        let key_help = "q closes it";
        DocumentationPane { rows, height, mode, key_help, ..DocumentationPane::default() }
    }

    fn shown_rows(&self) -> Vec<Row> {
        let (view, document) = (&self.view, &self.document);
        let differences = Differences::default();
        let plain = Colors::default();
        let colors = self.highlights.as_ref().map_or(&plain, |highlights| highlights.laid());
        let mut rows = view.rows(view.shown(), document, colors, &[], &differences);
        self.mark_links(&mut rows);
        if let Some(highlights) = &self.highlights {
            for row in &mut rows {
                let start = self.source(document.text().line_start(row.line - 1));
                highlights.mark_heading(row, self.text.place(start).line);
            }
        }
        if self.layout != Layout::Never {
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
            let cells = |link: &Link| self.view.covered(shown, row, &self.laid_range(&link.cells));
            row.links = links.filter_map(cells).collect();
        }
    }

    /// Returns the link at a row and a cell of the pane. The cell directly after a link belongs to it,
    /// because a click on the right half of a character has the next cell.
    pub fn link_in_pane(&self, row: usize, cell: usize) -> Option<Link> {
        let rows = self.shown_rows();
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
        let mut breaks = Vec::new();
        let mut laid = String::new();
        let mut lines = Vec::new();
        let mut start = 0;
        for (index, line) in self.text.to_string().split('\n').enumerate() {
            if index > 0 {
                laid.push('\n');
            }
            let starts = self.row_starts(line);
            let mut next = starts.iter().copied().peekable();
            let mut length = 0;
            for (column, character) in line.chars().enumerate() {
                if next.next_if_eq(&column).is_some() {
                    laid.push('\n');
                }
                laid.push(character);
                length = column + 1;
            }
            breaks.extend(starts.iter().map(|column| start + column));
            start += length + 1;
            lines.push(starts);
        }
        self.breaks = Breaks::new(breaks);
        self.document = locked(Text::from(laid.as_str()));
        if let Some(highlights) = &mut self.highlights {
            highlights.lay_out(&lines, self.document.text());
        }
        self.select_source(&selections);
    }

    /// Returns the columns of a line where its rows start, except the first one.
    fn row_starts(&self, line: &str) -> Vec<usize> {
        let wrap = match self.layout {
            Layout::Never => return Vec::new(),
            Layout::Words => Wrap::words(self.width),
            Layout::Characters => Wrap { room: self.width, by_words: false, first: 0 },
        };
        wrap.starts(line).collect()
    }

    /// Converts a position in `document` to one in `text`.
    fn source(&self, position: usize) -> usize {
        self.breaks.source(position)
    }

    /// Converts a position in `text` to one in `document`.
    fn laid(&self, position: usize) -> usize {
        self.breaks.laid(position)
    }

    /// Converts a range in `text` that is not empty to one in `document`.
    fn laid_range(&self, range: &Range<usize>) -> Range<usize> {
        self.breaks.laid_range(range)
    }

    /// Returns `text` with the selections.
    fn source_document(&self) -> Document {
        let mut document = Document::new(self.text.clone());
        document.select(&self.source_selections());
        document
    }

    /// Selects ranges of `text`.
    fn select_source(&mut self, selections: &Selections) {
        self.document.select(&self.breaks.laid_selections(selections));
    }

    /// Returns the selections as ranges of `text`.
    pub fn source_selections(&self) -> Selections {
        self.breaks.source_selections(self.document.selections())
    }
}
