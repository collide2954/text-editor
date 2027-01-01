use std::collections::{BTreeMap, VecDeque};
use std::iter;
use std::ops::Range;

use text_editor_protocol::{Difference, Fault, FileId, Language, Service};
use text_editor_text::{
    Arguments, Change, Document, Edit, Motion, Place, Query, Selection, Selections, Side, Syntax,
    Text, arguments, brackets_at,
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
use crate::panes::PaneId;
use crate::path;
use crate::plugin_view::{AllPictures, PluginView};
use crate::prose;
use crate::question::shown;
use crate::results::Results;
use crate::screen::{Covered, DIGITS, Row, View, found_in};
use crate::wrapping::Wrap;

mod sights;

use self::sights::Sight;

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
    /// A new host opens the file first.
    Reopening,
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

/// The file of a buffer on the disk, compared with the version that was last read or written.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OnDisk {
    #[default]
    Same,
    /// Another program has changed the file, and the changes in the buffer are not saved.
    Changed,
    /// Another program has deleted the file, so that only the buffer has the text.
    Deleted,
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
    /// The results of a search in the project, if this is their buffer.
    pub results: Option<Box<Results>>,
    /// The number of the file in these results, if they show its text.
    pub found: Option<usize>,
    pub document: Document,
    /// The pane to which the next fields and the cursors belong. It is `None` while no pane shows the
    /// file.
    pane: Option<PaneId>,
    pub view: View,
    covered: Option<Covered>,
    /// The width of the pane in cells.
    width: usize,
    /// Whether the next frame scrolls to the cursor.
    pub follows: bool,
    /// The start of the first row for the next frame, in a file from the last session.
    start: Option<Place>,
    /// The other panes that show the file.
    sights: Vec<Sight>,
    /// Whether the user wants wrapped lines in this buffer, or `None` without a choice.
    wraps: Option<bool>,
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
    pub on_disk: OnDisk,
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
        let is_changed = saved.is_none_or(|saved| saved != *disk);
        self.on_disk = if is_changed { OnDisk::Changed } else { OnDisk::Same };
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
        // The change below is from this text to the document.
        self.view.wrap_again(self.wrap(), self.colors.text());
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
        (self.revision, self.saving, self.on_disk) = (0, None, OnDisk::Same);
        let change = difference(self.colors.text(), now, self.cursor());
        if change.is_empty() {
            let step = self.document.seal_step();
            self.document.set_saved(Some(step));
        } else {
            // The other panes already show the document, so the change does not move their cursors.
            let sights = std::mem::take(&mut self.sights);
            self.follow(&change);
            self.sights = sights;
            if self.document.is_saved() {
                self.document.set_saved(None);
            }
        }
        change
    }

    /// Shows the first rows in the next frame, which knows the size of the pane.
    pub const fn show_start(&mut self) {
        self.start = Some(Place { line: 0, column: 0 });
    }

    /// Shows another document in this buffer, and returns the old one.
    pub fn replace_document(&mut self, document: Document) -> Document {
        let old = std::mem::replace(&mut self.document, document);
        self.colors = Colors::new(self.document.text().clone());
        self.changes.clear();
        self.revision += 1;
        self.view.renew(self.wrap(), self.document.text());
        self.follows = true;
        // The other panes get the new text here, before a change of it.
        for pane in self.panes().collect::<Vec<_>>() {
            self.in_pane(pane, |_| {});
        }
        old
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
        if let Some(results) = &self.results {
            return &results.root;
        }
        self.plugin_view.as_ref().map_or_else(|| self.path(), |view| &view.plugin_name)
    }

    /// Whether this is the `*scratch*` buffer.
    pub const fn is_scratch(&self) -> bool {
        self.host.is_none()
            && self.listing.is_none()
            && self.plugin_view.is_none()
            && self.git.is_none()
            && self.results.is_none()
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
        if self.results.is_some() {
            return "*search*";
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

    /// Returns what a close of the buffer would lose, as the start of a question.
    pub fn not_saved(&self) -> String {
        match self.host {
            Some(_) if self.is_deleted() && !self.is_modified() => self.deleted(),
            Some(_) => format!("{} is not saved", self.name()),
            None if self.has_new_names() => {
                format!("The new names in {} are not used", self.name())
            }
            None if self.results.is_some() => {
                "The files with the last changes in *search* are still opening".into()
            }
            None if self.git.is_some() => format!("{} is without a commit", self.name()),
            None if self.is_scratch() => "*scratch* is not saved".into(),
            None if self.has_text_of_user() => format!("The text in {} is not sent", self.name()),
            None => format!("{} has unfinished work", self.name()),
        }
    }

    /// Returns the start of a question if a plugin runs code of the file, which a close would stop.
    pub fn running_code(&self) -> Option<String> {
        self.standing(0).next().map(|_| format!("Code in {} is running", self.name()))
    }

    /// Returns the message that another program has deleted the file.
    pub fn deleted(&self) -> String {
        format!("{} was deleted on disk", self.name())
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
        if let Some(results) = &self.results {
            return results.waiting().next().is_some();
        }
        let is_overwritten = match self.saving {
            Some(Saving::Writing { step, .. }) => step != self.document.step(),
            _ => false,
        };
        !self.is_listing() && (is_overwritten || !self.document.is_saved())
    }

    /// Whether a close of the buffer would lose something of the user.
    pub fn is_unsaved(&self) -> bool {
        self.is_modified() || self.is_deleted() || self.has_new_names()
    }

    pub fn is_changed_on_disk(&self) -> bool {
        self.on_disk == OnDisk::Changed
    }

    pub fn is_deleted(&self) -> bool {
        self.on_disk == OnDisk::Deleted
    }

    /// Whether the listing has edited names.
    fn has_new_names(&self) -> bool {
        self.listing.as_ref().is_some_and(|listing| !listing.new_names().is_empty())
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
        if let Some(listing) = &self.listing {
            return listing.rows(view, shown, document, self.width);
        }
        if let Some(own) = &self.plugin_view {
            return own.rows(view, shown, document, pictures.get(&own.plugin), self.width);
        }
        if let Some(git) = &self.git {
            return git.rows(view, shown, document, self.width);
        }
        let text = document.text();
        let mut rows = view.rows(shown.clone(), document, colors, faults, differences);
        if let Some(results) = &self.results {
            results.decorate(view, &mut rows);
            return rows;
        }
        for bracket in self.brackets().into_iter().flatten() {
            for row in &mut rows {
                row.brackets.extend(view.covered(text, row, &(bracket..bracket + 1)));
            }
        }
        view.with_blocks(shown, rows, text, blocks, pictures)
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
        self.view.set_blocks(self.blocks.heights(self.document.text()), &self.document);
    }

    /// Whether the file is prose, whose lines are wrapped. The plugin of its language decides this alone,
    /// because a file such as `CMakeLists.txt` can be code.
    fn has_prose(&self) -> bool {
        self.git.is_some()
            || match &self.language {
                Some(language) => language.is_prose,
                None => prose::is_prose(self.name()),
            }
    }

    /// Whether the lines of a file or of a message are wrapped.
    fn wraps(&self) -> bool {
        !self.is_listing() && self.wraps.unwrap_or_else(|| self.has_prose())
    }

    /// Returns the rule by which the lines are wrapped, or `None` if they are not wrapped.
    fn wrap(&self) -> Option<Wrap> {
        if let Some(view) = self.input_view() {
            return Some(view.wrap(self.width));
        }
        // The width is not known before the first frame.
        (self.wraps() && self.view.cells > 0).then(|| Wrap::words(self.view.cells))
    }

    /// Wraps the lines, or stops it. Returns whether they are wrapped now, or `None` if they never are.
    pub fn toggle_wrap(&mut self) -> Option<bool> {
        if self.is_listing() {
            return None;
        }
        self.wraps = Some(!self.wraps());
        self.renew_wrap();
        self.wraps
    }

    /// Wraps the lines again after a change of the width or of the rule.
    fn renew_wrap(&mut self) {
        let (old, new) = (self.view.wrap(), self.wrap());
        if old == new {
            return;
        }
        let is_shown = self.view.shown().contains(&self.row_of_cursor());
        self.view.set_wrap(new, &self.document);
        if old.is_some() != new.is_some() {
            // The cursor can be far to the right in a line that is no longer wrapped.
            self.follows |= is_shown;
            // The next movement up or down starts from the present cell of the cursor.
            let selections = self.document.selections().clone();
            self.document.select(&selections);
        }
    }

    /// Wraps the input of a plugin view again after a change of the text.
    pub fn wrap_input(&mut self) {
        self.view.wrap_again(self.wrap(), self.document.text());
    }

    /// Returns the matches of a query in the visible lines.
    pub fn find_shown(&self, query: &Query) -> Vec<Range<usize>> {
        let (text, is_plain) = (self.document.text(), self.plugin_view.is_none());
        let mut rows = self.view.bare_rows(text, &self.view.shown());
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
                view.mark_found(&self.view, rows, text, matches, current, self.width);
            }
            (None, None) => self.view.mark_found(rows, text, matches, current),
        }
    }

    /// Returns the number of cells for the text of a row. A listing has its columns there too.
    pub fn room(&self) -> usize {
        if self.is_listing() { self.width } else { self.view.cells }
    }

    /// Returns the cells that the largest line number needs beyond the usual ones.
    pub fn more_digits(&self) -> usize {
        if self.is_listing() {
            return 0;
        }
        let count = || self.document.text().line_count();
        let last = self.results.as_ref().map_or_else(count, |results| results.last_number());
        let digits = last.checked_ilog10().map_or(1, |digits| digits as usize + 1);
        digits.saturating_sub(DIGITS)
    }

    /// Sets the size of the view. `width` is the full width of the pane, and `cells` is the width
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
        self.renew_wrap();
        if let Some(start) = self.start.take() {
            let text = self.document.text();
            self.view.show(self.view.row_of(text, text.position(start)));
            self.follows = true;
        }
        if std::mem::take(&mut self.follows) {
            self.view.follow(&self.document);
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
            self.view.cover(count, &self.document, &mut self.covered);
        }
    }

    /// Keeps the text in its place after a click.
    pub fn keep_place(&mut self) {
        self.view.keep(&mut self.covered);
    }

    /// Returns the number of rows, which is larger than that of the lines if some are wrapped.
    pub fn row_count(&self) -> usize {
        self.view.row_count(self.document.text())
    }

    /// Returns the row of the cursor, counted from the first line.
    pub fn row_of_cursor(&self) -> usize {
        self.view.row_of(self.document.text(), self.cursor())
    }

    /// Moves the cursors. A movement up or down is by the rows of a wrapped line, and so is one to an end
    /// of the line in a file. A plugin view goes to the ends of the whole input.
    pub fn move_cursors(&mut self, motion: Motion, extend: bool) {
        let is_to_end = matches!(motion, Motion::LineStart | Motion::LineEnd);
        if is_to_end && self.plugin_view.is_some() {
            self.document.move_to(motion, extend);
        } else {
            self.view.move_to(&mut self.document, motion, extend);
        }
    }

    /// Cuts to the end of the line, or to the end of the row of a wrapped line in a file.
    pub fn kill_line(&mut self) -> (Vec<String>, Change) {
        if self.plugin_view.is_some() {
            return self.document.kill_line();
        }
        self.document.kill_to(|text, head| self.view.end_to_cut(text, head))
    }

    pub fn scroll(&mut self, rows: isize) {
        self.view.scroll(rows, self.document.text());
    }

    /// Sets the width of the pane in cells, to which an input is wrapped.
    pub const fn set_width(&mut self, width: usize) {
        self.width = width;
    }

    /// Returns the position in the text at a row and a cell of the view.
    pub fn position(&self, row: usize, cell: usize) -> usize {
        let line = self.view.line_of(self.view.first() + row);
        let (view, start) = match (&self.listing, &self.plugin_view) {
            (Some(listing), _) => listing.view_of(&self.view, line, self.width),
            (None, Some(own)) => own.view_of(&self.view, line, self.width),
            (None, None) => (self.view.clone(), 0),
        };
        view.position(self.document.text(), row, cell.saturating_sub(start))
    }

    pub fn mode(&self, is_active: bool) -> ModeLine {
        if let Some(listing) = &self.listing {
            let is_changed = self.has_new_names();
            return ModeLine {
                signs: mode::signs(false, !listing.is_typed(), is_changed),
                state: FileState { is_changed, ..FileState::default() },
                name: shown(listing.name()),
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
                part: self.view.part(self.document.text()),
                language: view.standing(),
                is_active,
                ..ModeLine::default()
            };
        }
        if let Some(git) = &self.git {
            let mode = git.mode(&self.view, &self.document, self.is_modified());
            return ModeLine { is_active, language: self.with_wrap(mode.language), ..mode };
        }
        let text = self.document.text();
        let place = text.place(self.cursor());
        let Kept { has_windows_line_ends, is_read_only } = self.kept;
        let plain = if self.results.is_some() { "Search" } else { "Text" };
        let language = self.language.as_ref().map_or(plain, |language| &language.name);
        let is_changed = self.is_unsaved() && self.results.is_none();
        let language: Vec<_> = iter::once(language).chain(self.standing(0)).collect();
        ModeLine {
            signs: mode::signs(has_windows_line_ends, is_read_only, is_changed),
            name: shown(self.label()),
            part: self.view.part(text),
            place: Some((place.line + 1, place.column + 1)),
            branch: self.branch.clone(),
            language: self.with_wrap(language.join(":")),
            notes: self.standing(1).map(str::to_owned).collect(),
            errors: self.faults.iter().filter(|fault| fault.is_error).count(),
            warnings: self.faults.iter().filter(|fault| !fault.is_error).count(),
            folder: path::folder(self.path())
                .map_or_default(|folder| shown(&path::from_home(folder))),
            state: FileState { is_changed, is_read_only, has_windows_line_ends },
            is_active,
            ..ModeLine::default()
        }
    }

    /// Adds the sign of wrapped lines to the language, as in the mode line of Emacs.
    fn with_wrap(&self, language: String) -> String {
        if self.view.wrap().is_some() { language + " Wrap" } else { language }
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
        let old = self.colors.text().clone();
        self.differences.follow(&old, change);
        self.colors.change(change);
        self.conflicts.follow(&old, self.colors.text(), change);
        if self.plugin_view.is_some() {
            self.wrap_input();
        } else {
            self.view.follow_change(change, &old, self.colors.text());
        }
        if self.plugin_view.is_none() {
            for sight in &mut self.sights {
                sight.follow(change, [&old, self.colors.text()], &self.document);
            }
        }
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
