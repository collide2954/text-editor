use std::borrow::Cow;
use std::collections::{BTreeMap, VecDeque};
use std::iter;
use std::ops::Range;

use text_editor_protocol::{Difference, Fault, FileId, Language, Service};
use text_editor_text::{
    Arguments, Change, Document, Edit, Motion, Query, Selection, Selections, Side, Syntax, Text,
    arguments, brackets_at,
};

use crate::blocks::Blocks;
use crate::buttons::Buttons;
use crate::colors::Colors;
use crate::conflicts::Conflicts;
use crate::diff::smallest;
use crate::differences::Differences;
use crate::git_view::GitBuffer;
use crate::journal::Owner;
use crate::listing::Listing;
use crate::mode::{self, FileState, ModeLine};
use crate::path;
use crate::plugin_view::{AllPictures, PluginView};
use crate::screen::{Covered, Row, View, found_in};
use crate::wrapping::{Breaks, row_starts};

/// Number of changes that are kept, so that a late response can be mapped to the current version.
const OLD_CHANGES: usize = 1000;

#[derive(Clone, Debug)]
struct Host {
    file: FileId,
    path: String,
}

/// The line endings and the write permission of the file on disk.
#[derive(Clone, Copy, Debug, Default)]
pub struct Kept {
    pub has_windows_line_ends: bool,
    pub is_read_only: bool,
}

/// The state of a save in progress.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Saving {
    Formatting,
    /// The host is writing the text of the undo step `step`. `again` is set if another save was
    /// requested since then.
    Writing {
        step: usize,
        again: bool,
    },
}

/// The minimum distance between a change of an older version and each later change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Meeting {
    /// The changes can be adjacent, but cannot overlap.
    Next,
    /// At least one character is between the changes.
    Apart,
}

impl Meeting {
    fn allows(self, edit: &Edit, later: &Edit) -> bool {
        let (own, later) = (&edit.range, &later.range);
        match self {
            Self::Next => own.end <= later.start || later.end <= own.start,
            Self::Apart => own.end < later.start || later.end < own.start,
        }
    }
}

/// A document as it is drawn. A view of a plugin has the line breaks of its wrapped input.
#[derive(Debug)]
struct Laid<'a> {
    breaks: Breaks,
    document: Cow<'a, Document>,
}

impl Laid<'_> {
    /// Returns the selections in the original document. A cursor at the end of a row moves before the
    /// last character of the row, because the position after it belongs to the next row.
    fn source_selections(&self) -> Selections {
        let inside = self.document.selections().map(|Selection { anchor, head }| {
            let at = head - usize::from(self.breaks.is_before_break(head));
            Selection { anchor: if anchor == head { at } else { anchor }, head: at }
        });
        self.breaks.source_selections(&inside)
    }
}

/// An open file, a listing, or the `*scratch*` buffer that the editor starts with.
#[derive(Debug, Default)]
pub struct File {
    host: Option<Host>,
    /// The listing, if the buffer shows a folder instead of a file.
    pub listing: Option<Box<Listing>>,
    /// The view of a plugin, if this is one.
    pub plugin_view: Option<Box<PluginView>>,
    /// The buffer of the Git view, if this is one.
    pub git: Option<Box<GitBuffer>>,
    pub document: Document,
    pub view: View,
    covered: Option<Covered>,
    /// The width of the window in cells.
    width: usize,
    /// The selections after the last movement by rows in an input, and the drawn document with them.
    /// The document has the columns for the next movement.
    last_move: Option<(Selections, Document)>,
    /// Whether the next frame scrolls to the cursor.
    pub follows: bool,
    pub colors: Colors,
    /// The visible diagnostics, in the order of the text.
    faults: Vec<Fault>,
    /// All diagnostics of each language server.
    all_faults: BTreeMap<usize, Vec<Fault>>,
    differences: Differences,
    /// The conflicts of a merge in the text.
    pub conflicts: Conflicts,
    /// The number of changes since the file was opened.
    pub revision: u64,
    pub saving: Option<Saving>,
    /// Whether another program has changed the file, and the changes here are not saved.
    pub changed_on_disk: bool,
    /// The ID of the last call that replaced the whole text on the host.
    pub replaced: u64,
    /// Whether the file closes after the current save.
    pub closes: bool,
    /// The value of a counter when the file was last shown. A larger value is more recent.
    pub shown: u64,
    pub kept: Kept,
    pub branch: Option<String>,
    /// The language of the file, as defined by its plugin.
    pub language: Option<Language>,
    /// The program of each language server, and the server or the reason why it is off.
    pub services: BTreeMap<usize, (String, Service)>,
    /// The blocks of the plugins below the lines.
    pub blocks: Blocks,
    /// The buttons of the running plugins after the lines.
    pub buttons: Buttons,
    /// The texts of each plugin for the mode line. The first one follows the language.
    pub standings: BTreeMap<String, [String; 2]>,
    changes: VecDeque<Change>,
    /// The positions with a name, which move with the text.
    pub names: BTreeMap<char, usize>,
    /// The buffer whose journal has the undo steps. After a move, it is not this one.
    pub journal: Option<Owner>,
    /// The revision that the journal could not store. It gets another chance after the next change
    /// and after a save.
    pub not_stored: Option<u64>,
}

impl File {
    pub fn new(file: FileId, path: String, text: &str) -> Self {
        let conflicts = Conflicts::find(text);
        let text = Text::from(text);
        Self {
            host: Some(Host { file, path }),
            conflicts,
            colors: Colors::new(text.clone()),
            document: Document::new(text),
            ..Self::default()
        }
    }

    /// Continues with the document of an earlier window. Returns its unsaved changes, which the host
    /// does not have yet.
    pub fn restore(&mut self, mut document: Document) -> Change {
        self.journal = self.owner();
        document.keep_entries();
        let disk = self.document.text();
        if document.is_saved() || document.text() == disk {
            let change = difference(document.text(), disk.to_string(), 0);
            document.change(&change, None);
            if !document.is_saved() {
                let step = document.seal_step();
                document.set_saved(Some(step));
            }
            document.select(&Selections::default());
            self.document = document;
            return Change::default();
        }
        let saved = document.saved().map(|step| document.text_of(step));
        self.changed_on_disk = saved.is_none_or(|saved| saved != *disk);
        let change = difference(disk, document.text().to_string(), 0);
        self.document = document;
        self.follow(&change);
        self.follows = true;
        change
    }

    /// Whether the journal has the text of this buffer.
    pub const fn is_stored(&self) -> bool {
        self.journal.is_some() && self.not_stored.is_none()
    }

    /// Whether the journal has the undo steps under an earlier path of the buffer.
    pub fn has_moved(&self) -> bool {
        match &self.journal {
            Some(Owner::File(path)) => path != self.path(),
            Some(Owner::Scratch) => !self.is_scratch(),
            None => false,
        }
    }

    /// Whether the buffer has text that can be saved, so that it belongs in the journal.
    pub fn has_journal(&self) -> bool {
        self.host.is_some() || self.is_scratch()
    }

    /// Returns the name of the buffer in the journal.
    pub fn owner(&self) -> Option<Owner> {
        match &self.host {
            Some(host) => Some(Owner::File(host.path.clone())),
            None => self.is_scratch().then_some(Owner::Scratch),
        }
    }

    /// Changes the path of the file after a move. `text` is the content that the host read there.
    /// Returns the change from that content to the document, which the host does not have yet.
    pub fn move_to(&mut self, file: FileId, path: String, text: &str) -> Change {
        let now = self.document.text().to_string();
        self.host = Some(Host { file, path });
        self.colors = Colors::new(Text::from(text));
        self.conflicts = Conflicts::find(text);
        self.faults.clear();
        self.all_faults.clear();
        self.differences = Differences::default();
        // The host sends the language only if a plugin supports the new name.
        self.language = None;
        self.services.clear();
        self.blocks = Blocks::default();
        self.buttons = Buttons::default();
        self.standings.clear();
        self.show_blocks();
        self.changes.clear();
        (self.revision, self.saving) = (0, None);
        let change = difference(self.colors.text(), now, self.cursor());
        if change.is_empty() {
            let step = self.document.seal_step();
            self.document.set_saved(Some(step));
        } else {
            self.follow(&change);
            if self.document.is_saved() {
                self.document.set_saved(None);
            }
        }
        change
    }

    /// Returns the change from the document to a new text, with small edits, so that the cursor and
    /// the view keep their positions in the text.
    pub fn change_to(&self, text: &str) -> Change {
        difference(self.document.text(), text, self.cursor())
    }

    pub fn id(&self) -> Option<FileId> {
        self.host.as_ref().map(|host| host.file)
    }

    /// Returns the path of the file or of the listed folder.
    pub fn path(&self) -> &str {
        match (&self.host, &self.listing) {
            (Some(host), _) => &host.path,
            (None, Some(listing)) => listing.path(),
            (None, None) => "",
        }
    }

    /// Returns the path of the file, the name of the plugin that has the view, or the folder of the
    /// repository.
    pub fn about(&self) -> &str {
        if let Some(git) = &self.git {
            return git.folder();
        }
        self.plugin_view.as_ref().map_or_else(|| self.path(), |view| &view.plugin_name)
    }

    /// Whether this is the `*scratch*` buffer.
    pub const fn is_scratch(&self) -> bool {
        self.host.is_none()
            && self.listing.is_none()
            && self.plugin_view.is_none()
            && self.git.is_none()
    }

    /// Whether the rows are drawn without line numbers and fringes.
    pub fn is_listing(&self) -> bool {
        let is_status = self.git.as_ref().is_some_and(|git| git.message().is_none());
        self.listing.is_some() || self.plugin_view.is_some() || is_status
    }

    /// Returns the name of the file or of the listed folder, without its path.
    pub fn name(&self) -> &str {
        if let Some(git) = &self.git {
            return git.name();
        }
        match (&self.listing, &self.plugin_view) {
            (Some(listing), _) => listing.name(),
            (None, Some(view)) => &view.name,
            (None, None) => path::name(self.path()),
        }
    }

    /// Returns the name of the buffer.
    pub fn label(&self) -> &str {
        if self.is_scratch() { "*scratch*" } else { self.name() }
    }

    pub fn not_saved(&self) -> String {
        match self.host {
            Some(_) => format!("{} is not saved", self.name()),
            None if self.git.is_some() => format!("{} is without a commit", self.name()),
            None if self.is_scratch() => "*scratch* is not saved".into(),
            None if self.has_text_of_user() => format!("The text in {} is not sent", self.name()),
            None => format!("{} has unfinished work", self.name()),
        }
    }

    /// Returns the end of the message that a file is not saved because the host has ended.
    pub const fn recovery(&self) -> &'static str {
        if self.is_stored() { ". The next start can recover it" } else { "" }
    }

    /// Whether the text differs from the one on the disk, or from the one that the host is writing.
    /// A view of a plugin is modified if closing it would lose something.
    pub fn is_modified(&self) -> bool {
        if let Some(view) = &self.plugin_view {
            return view.is_unfinished || self.has_text_of_user();
        }
        let is_overwritten = match self.saving {
            Some(Saving::Writing { step, .. }) => step != self.document.step(),
            _ => false,
        };
        !self.is_listing() && (is_overwritten || !self.document.is_saved())
    }

    /// Whether a save was requested and is not sent to the host yet.
    pub const fn waits_to_be_written(&self) -> bool {
        matches!(self.saving, Some(Saving::Formatting | Saving::Writing { again: true, .. }))
    }

    /// Whether the save in progress writes the current text.
    pub fn is_being_saved(&self) -> bool {
        match self.saving {
            Some(Saving::Writing { step, again: false }) => step == self.document.step(),
            saving => saving.is_some(),
        }
    }

    pub fn cursor(&self) -> usize {
        self.document.selections().cursor()
    }

    /// Returns the rows in a range, which counts the lines and the rows of the blocks together.
    pub fn rows(&self, shown: Range<usize>, pictures: &AllPictures) -> Vec<Row> {
        let Self { view, document, colors, faults, differences, blocks, .. } = self;
        let lines = view.lines_in(&shown);
        if let Some(listing) = &self.listing {
            return listing.rows(view, lines, document, self.width);
        }
        if let Some(own) = &self.plugin_view {
            let pictures = pictures.get(&own.plugin);
            return own.rows(view, lines, &self.laid().document, pictures, self.width);
        }
        if let Some(git) = &self.git {
            return git.rows(view, lines, document, self.width);
        }
        let mut lines = view.rows(lines, document, colors, faults, differences);
        for bracket in self.brackets().into_iter().flatten() {
            let line = document.text().place(bracket).line;
            if let Some(row) = lines.iter_mut().find(|row| row.line == line + 1) {
                let cells = view.covered(document.text(), line, &(bracket..bracket + 1));
                row.brackets.extend(cells);
            }
        }
        view.with_blocks(shown, lines, document.text(), blocks, pictures)
    }

    /// Returns the positions of the bracket at the cursor and of its partner. More than one cursor or
    /// a selection has none, because the marks would be hard to tell apart.
    fn brackets(&self) -> Option<[usize; 2]> {
        let (text, selections) = (self.document.text(), self.document.selections());
        let is_code = |position| match self.colors.syntax(text.place(position)) {
            Syntax::Code | Syntax::Tag => true,
            Syntax::Comment | Syntax::Literal => false,
        };
        let has_one = selections.len() == 1 && selections.primary().is_empty();
        has_one.then(|| brackets_at(text, self.cursor(), is_code))?
    }

    /// Updates the view after a change of the blocks. The line of the cursor keeps its row.
    pub fn show_blocks(&mut self) {
        self.view.set_heights(self.blocks.heights(self.document.text()), &self.document);
    }

    /// Returns the matches of a query in the visible lines.
    pub fn find_shown(&self, query: &Query) -> Vec<Range<usize>> {
        let (text, is_plain) = (self.document.text(), self.plugin_view.is_none());
        let shown = self.view.lines_in(&self.view.shown());
        let mut rows: Vec<Row> = shown.map(|line| Row::empty(line + 1)).collect();
        let lines = if is_plain { self.view.shown_lines(text) } else { 0..text.line_count() };
        let range = text.line_start(lines.start)..text.line_end(lines.end - 1);
        let found = query.find(&Text::from(text.slice(range.clone()).as_str()));
        let found: Vec<_> = found
            .into_iter()
            .map(|found| found.start + range.start..found.end + range.start)
            .collect();
        self.mark_found(&mut rows, &found, None);
        found_in(&rows, &found)
    }

    /// Adds the matches of a search to the rows. `current` is the index of the match at the cursor.
    pub fn mark_found(&self, rows: &mut [Row], matches: &[Range<usize>], current: Option<usize>) {
        let text = self.document.text();
        match (&self.listing, &self.plugin_view) {
            (Some(listing), _) => {
                listing.mark_found(&self.view, rows, text, matches, current, self.width);
            }
            (None, Some(view)) => {
                let Laid { breaks, document } = self.laid();
                let matches: Vec<_> =
                    matches.iter().map(|found| breaks.laid_range(found)).collect();
                view.mark_found(&self.view, rows, document.text(), &matches, current, self.width);
            }
            (None, None) => self.view.mark_found(rows, text, matches, current),
        }
    }

    /// Sets the size of the view. `width` is the full width of the window, and `cells` is the width
    /// without the line numbers. A listing is drawn without line numbers and uses `width`.
    pub fn fit(&mut self, rows: usize, cells: usize, width: usize, has_icons: bool) {
        self.view.uncover(&mut self.covered);
        if let Some(listing) = &mut self.listing {
            listing.has_icons = has_icons;
        }
        self.set_width(width);
        let git = self.git.as_ref().filter(|_| self.is_listing());
        let cells = git.map_or(cells, |git| git.room(width));
        let cells = self.listing.as_ref().map_or(cells, |listing| listing.room(width) + 1);
        self.follows |= (self.view.rows, self.view.cells) != (rows, cells);
        (self.view.rows, self.view.cells) = (rows.max(1), cells.max(1));
        if std::mem::take(&mut self.follows) {
            let mut view = self.view.clone();
            view.follow(&self.laid().document);
            self.view = view;
            let line = self.document.text().place(self.cursor()).line;
            // The view of the path does not depend on that of the names, and a plugin fits its lines
            // to the window.
            if self.listing.is_some() && line == 0 || self.plugin_view.is_some() {
                self.view.left = 0;
            }
        }
    }

    /// Leaves out the last rows of the view after [`File::fit`].
    pub fn cover(&mut self, count: usize) {
        if count > 0 || self.covered.is_some() {
            let line = self.row_of_cursor();
            self.view.cover(count, line, &mut self.covered);
        }
    }

    /// Returns the document as it is drawn.
    fn laid(&self) -> Laid<'_> {
        let mut splits = Vec::new();
        if let Some(view) = self.input_view() {
            let text = self.document.text();
            for line in view.height()..text.line_count() {
                let content = text.line(line).unwrap_or_default();
                let starts = row_starts(&content, view.input_width(self.width), true);
                splits.extend(starts.into_iter().map(|column| text.line_start(line) + column));
            }
        }
        let breaks = Breaks::new(splits);
        if breaks.is_empty() {
            return Laid { breaks, document: Cow::Borrowed(&self.document) };
        }
        let mut document = Document::new(self.document.text().clone());
        let edits = breaks.positions().iter().map(|&position| Edit::new(position..position, "\n"));
        document.change(&Change::new(edits.collect()).unwrap_or_default(), None);
        document.select(&breaks.laid_selections(self.document.selections()));
        Laid { breaks, document: Cow::Owned(document) }
    }

    /// Returns the number of rows, which is larger than that of the lines if an input is wrapped.
    pub fn row_count(&self) -> usize {
        self.laid().document.text().line_count()
    }

    /// Returns the row of the cursor, counted from the first line.
    pub fn row_of_cursor(&self) -> usize {
        let laid = self.laid();
        laid.document.text().place(laid.document.selections().cursor()).line
    }

    pub fn scroll(&mut self, lines: isize) {
        let mut view = self.view.clone();
        view.scroll(lines, self.laid().document.text());
        self.view = view;
    }

    /// Scrolls a view with an input by a page, and returns the motion that keeps the cursor in its row.
    pub fn page(&mut self, is_down: bool) -> Motion {
        let mut view = self.view.clone();
        let laid = self.laid();
        let motion =
            if is_down { view.page_down(&laid.document) } else { view.page_up(&laid.document) };
        self.view = view;
        motion
    }

    /// Moves the cursors in a view with an input. A movement up or down is by rows instead of lines.
    pub fn move_by_rows(&mut self, motion: Motion, extend: bool) {
        let is_vertical =
            matches!(motion, Motion::Up | Motion::Down | Motion::LinesUp(_) | Motion::LinesDown(_));
        let last = self.last_move.take();
        let mut laid = self.laid();
        if laid.breaks.is_empty() || !is_vertical {
            self.document.move_to(motion, extend);
            return;
        }
        if let Some((selections, document)) = last
            && selections == *self.document.selections()
            && document.text() == laid.document.text()
        {
            laid.document = Cow::Owned(document);
        }
        laid.document.to_mut().move_to(motion, extend);
        let selections = laid.source_selections();
        let moved = laid.document.into_owned();
        self.document.select(&selections);
        self.last_move = Some((self.document.selections().clone(), moved));
    }

    /// Sets the width of the window in cells, to which an input is wrapped.
    pub const fn set_width(&mut self, width: usize) {
        self.width = width;
    }

    /// Returns the position in the text at a row and a cell of the view.
    pub fn position(&self, row: usize, cell: usize) -> usize {
        let line = self.view.top + row;
        let (view, start) = match (&self.listing, &self.plugin_view) {
            (Some(listing), _) => listing.view_of(&self.view, line, self.width),
            (None, Some(own)) => own.view_of(&self.view, line, self.width),
            (None, None) => (self.view.clone(), 0),
        };
        let Laid { breaks, document } = self.laid();
        let position = view.position(document.text(), row, cell.saturating_sub(start));
        // The position after the last character of a wrapped row belongs to the next row.
        breaks.source(position - usize::from(breaks.is_before_break(position)))
    }

    pub fn mode(&self, is_active: bool) -> ModeLine {
        if let Some(listing) = &self.listing {
            let is_changed = !listing.new_names().is_empty();
            return ModeLine {
                signs: mode::signs(false, !listing.is_typed(), is_changed),
                state: FileState { is_changed, ..FileState::default() },
                name: listing.name().to_owned(),
                part: mode::part(self.view.top, self.view.rows, self.document.text().line_count()),
                branch: listing.branch.clone(),
                language: if listing.is_typed() {
                    "Editable Dired".into()
                } else {
                    format!("Dired by {}", listing.order())
                },
                is_active,
                ..ModeLine::default()
            };
        }
        if let Some(view) = &self.plugin_view {
            return ModeLine {
                signs: mode::signs(false, !view.has_input(), false),
                name: view.name.clone(),
                part: mode::part(self.view.top, self.view.rows, self.row_count()),
                language: view.standing(),
                is_active,
                ..ModeLine::default()
            };
        }
        if let Some(git) = &self.git {
            let mode = git.mode(&self.view, &self.document, self.is_modified());
            return ModeLine { is_active, ..mode };
        }
        let text = self.document.text();
        let place = text.place(self.cursor());
        let Kept { has_windows_line_ends, is_read_only } = self.kept;
        let language = self.language.as_ref().map_or("Text", |language| &language.name);
        let is_changed = self.is_modified();
        ModeLine {
            signs: mode::signs(has_windows_line_ends, is_read_only, is_changed),
            name: self.label().to_owned(),
            part: self.view.part(text),
            place: Some((place.line + 1, place.column + 1)),
            branch: self.branch.clone(),
            language: iter::once(language).chain(self.standing(0)).collect::<Vec<_>>().join(":"),
            notes: self.standing(1).map(str::to_owned).collect(),
            errors: self.faults.iter().filter(|fault| fault.is_error).count(),
            warnings: self.faults.iter().filter(|fault| !fault.is_error).count(),
            folder: path::folder(self.path()).map_or_default(path::from_home),
            state: FileState { is_changed, is_read_only, has_windows_line_ends },
            is_active,
            ..ModeLine::default()
        }
    }

    /// Returns the texts of the plugins at a place of the mode line.
    fn standing(&self, place: usize) -> impl Iterator<Item = &str> {
        let texts = self.standings.values().map(move |texts| texts[place].as_str());
        texts.filter(|text| !text.is_empty())
    }

    /// Returns the range of the name at a position, or directly before it.
    pub fn name_at(&self, position: usize) -> Option<Range<usize>> {
        let text = self.document.text();
        let place = text.place(position);
        let line: Vec<char> = text.line(place.line)?.chars().collect();
        let (before, after) = line.split_at_checked(place.column)?;
        let before = before.iter().rev().take_while(|character| is_part(**character)).count();
        let after = after.iter().take_while(|character| is_part(**character)).count();
        let first = line.get(place.column - before).filter(|character| is_part(**character))?;
        (!first.is_numeric()).then_some(position - before..position + after)
    }

    /// Returns the start of the name before a position. After a number or a symbol, this is the
    /// position itself.
    pub fn name_start(&self, position: usize) -> usize {
        let text = self.document.text();
        let line = text.slice(text.line_start(text.place(position).line)..position);
        let letters = line.chars().rev().take_while(|character| is_part(*character));
        let count = letters.clone().count();
        if letters.last().is_some_and(char::is_numeric) { position } else { position - count }
    }

    /// Returns the innermost call whose arguments contain a position.
    pub fn arguments_at(&self, position: usize) -> Option<Arguments> {
        arguments(self.document.text(), |place| self.colors.syntax(place), position)
    }

    /// Whether a position is inside a comment or a string literal, according to the syntax
    /// highlighting.
    pub fn is_prose(&self, position: usize) -> bool {
        self.colors.prose(position).is_some()
    }

    /// Records a change of the document, and shifts the highlights, the diagnostics and the
    /// differences with it. In a listing, it updates the edited names instead.
    pub fn follow(&mut self, change: &Change) {
        if let Some(listing) = &mut self.listing {
            listing.type_names(&self.document.text().to_string());
            return;
        }
        self.revision += 1;
        self.differences.follow(self.colors.text(), change);
        let old = self.colors.text().clone();
        self.colors.change(change);
        self.conflicts.follow(&old, self.colors.text(), change);
        move_faults(&mut self.faults, change);
        self.all_faults.values_mut().for_each(|faults| move_faults(faults, change));
        self.blocks.follow(change);
        self.buttons.follow(change);
        self.show_blocks();
        self.changes.push_back(change.clone());
        if self.changes.len() > OLD_CHANGES {
            self.changes.pop_front();
        }
    }

    /// Returns the changes after a revision, or `None` if some of them are no longer kept.
    pub fn since(&self, revision: u64) -> Option<impl Iterator<Item = &Change>> {
        let newer = usize::try_from(self.revision.checked_sub(revision)?).ok()?;
        Some(self.changes.range(self.changes.len().checked_sub(newer)?..))
    }

    /// Maps a position in an older revision to the current document.
    pub fn moved(&self, position: usize, revision: u64, side: Side) -> Option<usize> {
        Some(self.since(revision)?.fold(position, |position, change| change.map(position, side)))
    }

    /// Maps a change of an older revision to the current document. Returns `None` if one of its
    /// edits is closer to a later change than `meeting` allows.
    pub fn today(&self, change: &Change, revision: u64, meeting: Meeting) -> Option<Change> {
        let mut edits = change.edits().to_vec();
        for later in self.since(revision)? {
            for edit in &mut edits {
                if !later.edits().iter().all(|later| meeting.allows(edit, later)) {
                    return None;
                }
                let side = if edit.range.is_empty() { Side::Before } else { Side::After };
                let start = later.map(edit.range.start, side);
                edit.range = start..later.map(edit.range.end, Side::Before).max(start);
            }
        }
        let change = Change::new(edits).ok()?;
        let end = change.edits().last().map_or(0, |edit| edit.range.end);
        (end <= self.document.text().len()).then_some(change)
    }

    /// Stores the differences of a revision. Outdated ones are ignored, because the host sends
    /// newer ones soon.
    pub fn receive_differences(&mut self, revision: u64, differences: Vec<Difference>) {
        if revision == self.revision {
            self.differences.receive(differences);
        }
    }

    /// Stores the diagnostics of one language server for a revision, and shifts them with the changes
    /// since then.
    pub fn receive_faults(&mut self, server: usize, revision: u64, mut faults: Vec<Fault>) {
        let newer = usize::try_from(self.revision.saturating_sub(revision)).unwrap_or(usize::MAX);
        let old = self.changes.len().saturating_sub(newer);
        for change in self.changes.range(old..) {
            move_faults(&mut faults, change);
        }
        self.all_faults.insert(server, faults);
        self.faults = without_duplicates(&self.all_faults);
    }

    /// Returns the message of the diagnostic under the cursor, or else of the first one on the line,
    /// without line breaks and tabs. The number is that of the other diagnostics on the line.
    pub fn fault_here(&self) -> Option<(String, usize)> {
        let (text, cursor) = (self.document.text(), self.cursor());
        let line = text.place(cursor).line;
        let (start, end) = (text.line_start(line), text.line_end(line));
        let is_here = |fault: &&Fault| fault.start <= end && fault.end >= start;
        let faults: Vec<_> = self.faults.iter().filter(is_here).collect();
        // The last start is that of the innermost diagnostic. Among equal ones, the first is the
        // most severe.
        let under = faults.iter().rev().filter(|fault| (fault.start..=fault.end).contains(&cursor));
        let fault = under.max_by_key(|fault| fault.start).or(faults.first())?;
        Some((in_one_line(&fault.message), faults.len() - 1))
    }

    /// Returns a cursor at the next diagnostic, or at the first one if none follows.
    pub fn next_fault(&self) -> Option<Selection> {
        let head = self.cursor();
        let next = self.faults.iter().find(|fault| fault.start > head).or(self.faults.first());
        next.map(|fault| Selection::cursor(fault.start))
    }
}

fn difference(old: &Text, new: impl Into<String>, cursor: usize) -> Change {
    let change = Change::new(vec![Edit::new(0..old.len(), new)]).unwrap_or_default();
    smallest(&change, old, cursor).unwrap_or_default()
}

/// Whether a character can be part of a name.
pub fn is_part(character: char) -> bool {
    character.is_alphanumeric() || character == '_'
}

/// Returns the diagnostics of all servers. Two servers often report the same problem in different
/// words, so each range has only the diagnostics of one server. A server with an error takes
/// precedence, and then the first one.
fn without_duplicates(all: &BTreeMap<usize, Vec<Fault>>) -> Vec<Fault> {
    let of_server = |(server, faults): (&usize, &Vec<Fault>)| {
        let server = *server;
        faults.clone().into_iter().map(move |fault| (server, fault))
    };
    let mut faults: Vec<(usize, Fault)> = all.iter().flat_map(of_server).collect();
    faults.sort_by_key(|(_, fault)| (fault.start, !fault.is_error));
    let mut chosen = BTreeMap::new();
    faults.retain(|(server, fault)| {
        chosen.entry((fault.start, fault.end)).or_insert(*server) == server
    });
    faults.into_iter().map(|(_, fault)| fault).collect()
}

/// Joins the lines of a message. A semicolon separates two lines without other punctuation.
fn in_one_line(message: &str) -> String {
    let mut joined = String::new();
    for line in message.lines() {
        for (index, word) in line.split_whitespace().enumerate() {
            if !joined.is_empty() {
                let is_open = index == 0 && !joined.ends_with(['.', ',', ':', ';', '!', '?']);
                joined.push_str(if is_open { "; " } else { " " });
            }
            joined.push_str(word);
        }
    }
    joined
}

fn move_faults(faults: &mut [Fault], change: &Change) {
    for fault in faults {
        fault.start = change.map(fault.start, Side::After);
        fault.end = change.map(fault.end, Side::Before).max(fault.start);
    }
}
