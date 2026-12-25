use std::collections::VecDeque;
use std::ops::Range;

use text_editor_protocol::{Difference, Fault, FileId, Kind, Span};
use text_editor_text::{Change, Document, Edit, Selection, Side, Text};

use crate::colors::Colors;
use crate::diff::smallest;
use crate::differences::Differences;
use crate::listing::Listing;
use crate::mode::{self, ModeLine};
use crate::path;
use crate::screen::{Row, View};
use crate::talk::Talk;

/// How many changes stay for answers that arrive late.
const OLD_CHANGES: usize = 1000;

#[derive(Clone, Debug)]
struct Host {
    file: FileId,
    path: String,
}

/// How the file is on the disk.
#[derive(Clone, Copy, Debug, Default)]
pub struct Kept {
    pub has_windows_line_ends: bool,
    pub is_read_only: bool,
}

/// How far the saving of a file is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Saving {
    Formatting,
    /// The file is on its way to the disk, and maybe it was saved again since.
    Writing {
        again: bool,
    },
}

/// How close a change may come to later ones.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Meeting {
    /// Next to them, but not over them.
    Next,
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

/// An open file, or the empty text that the editor starts with.
#[derive(Debug, Default)]
pub struct File {
    host: Option<Host>,
    /// The text is a listing of a folder, and not a file.
    pub listing: Option<Box<Listing>>,
    /// The text belongs to Telegram, and is not a file.
    pub talk: Option<Box<Talk>>,
    pub document: Document,
    pub view: View,
    /// The cells of the window.
    width: usize,
    /// The next screen shows the place of the cursor.
    pub follows: bool,
    pub colors: Colors,
    pub faults: Vec<Fault>,
    differences: Differences,
    /// The number of changes so far.
    pub revision: u64,
    pub saved: u64,
    pub saving: Option<Saving>,
    /// The last save failed, because another program had written the file.
    pub changed_on_disk: bool,
    /// The file closes after the save that runs.
    pub closes: bool,
    /// The turn in which the file was shown last.
    pub shown: u64,
    pub kept: Kept,
    pub branch: Option<String>,
    /// The name of the plugin that takes the file.
    pub language: Option<String>,
    changes: VecDeque<Change>,
}

impl File {
    pub fn new(file: FileId, path: String, text: &str) -> Self {
        let text = Text::from(text);
        Self {
            host: Some(Host { file, path }),
            colors: Colors::new(text.clone()),
            document: Document::new(text),
            ..Self::default()
        }
    }

    /// Takes the place of the file after a move, and the text that the host has read there. The
    /// change leads from that text to the present one, and is what the host does not have yet.
    pub fn move_to(&mut self, file: FileId, path: String, text: &str) -> Change {
        let now = self.document.text().to_string();
        self.host = Some(Host { file, path });
        self.colors = Colors::new(Text::from(text));
        self.faults.clear();
        self.differences = Differences::default();
        self.changes.clear();
        (self.revision, self.saved, self.saving) = (0, 0, None);
        let all = 0..self.colors.text().len();
        let change = Change::new(vec![Edit::new(all, now)]).unwrap_or_default();
        let change = smallest(&change, self.colors.text(), self.cursor()).unwrap_or_default();
        if !change.is_empty() {
            self.follow(&change);
        }
        change
    }

    pub fn id(&self) -> Option<FileId> {
        self.host.as_ref().map(|host| host.file)
    }

    /// The path of the file or of the listed folder.
    pub fn path(&self) -> &str {
        match (&self.host, &self.listing) {
            (Some(host), _) => &host.path,
            (None, Some(listing)) => listing.path(),
            (None, None) => "",
        }
    }

    /// What tells the file from another one with its name.
    pub fn about(&self) -> &str {
        match self.talk.as_deref() {
            Some(Talk::Chats(_)) => "The chats of Telegram",
            Some(Talk::Chat(_)) => "A chat of Telegram",
            None => self.path(),
        }
    }

    /// Whether it is the empty text and nothing else.
    pub const fn is_scratch(&self) -> bool {
        self.host.is_none() && self.listing.is_none() && self.talk.is_none()
    }

    /// Whether the rows have no numbers and fringes beside them.
    pub const fn is_listing(&self) -> bool {
        self.listing.is_some() || self.talk.is_some()
    }

    /// The last part of the path.
    pub fn name(&self) -> &str {
        match (&self.listing, &self.talk) {
            (Some(listing), _) => listing.name(),
            (None, Some(talk)) => talk.name(),
            (None, None) => path::name(self.path()),
        }
    }

    /// What the user reads in a list of files.
    pub fn label(&self) -> &str {
        if self.is_scratch() { "*scratch*" } else { self.name() }
    }

    pub fn not_saved(&self) -> String {
        match self.host {
            Some(_) => format!("{} is not saved", self.name()),
            None if self.room().is_some() => format!("The message in {} is not sent", self.name()),
            None => "*scratch* is not saved".into(),
        }
    }

    /// Whether the user would lose something without a save, or in a chat without a send.
    pub fn is_modified(&self) -> bool {
        match self.room() {
            Some(_) => !self.input().trim().is_empty(),
            None => self.revision != self.saved && !self.is_listing(),
        }
    }

    /// Whether the user saved the file and the host does not know it yet.
    pub const fn waits_to_be_written(&self) -> bool {
        matches!(self.saving, Some(Saving::Formatting | Saving::Writing { again: true }))
    }

    pub fn cursor(&self) -> usize {
        self.document.selections().primary().head
    }

    /// The rows for some lines of the text.
    pub fn rows(&self, lines: Range<usize>) -> Vec<Row> {
        if let Some(listing) = &self.listing {
            return listing.rows(&self.view, lines, &self.document, self.width);
        }
        if let Some(talk) = &self.talk {
            return talk.rows(&self.view, lines, &self.document, self.width);
        }
        self.view.rows(lines, &self.document, &self.colors, &self.faults, &self.differences)
    }

    /// Takes the size of the window. The first number of cells is beside the numbers of the lines,
    /// which a listing does not have.
    pub fn fit(&mut self, rows: usize, cells: usize, width: usize) {
        self.set_width(width);
        let cells = match (&self.listing, &self.talk) {
            (Some(listing), _) => listing.room(width) + 1,
            (None, Some(talk)) => talk.room(width),
            (None, None) => cells,
        };
        self.follows |= (self.view.rows, self.view.cells) != (rows, cells);
        (self.view.rows, self.view.cells) = (rows.max(1), cells.max(1));
        if std::mem::take(&mut self.follows) {
            self.view.follow(&self.document);
            let line = self.document.text().place(self.cursor()).line;
            if self.talk.as_ref().is_some_and(|talk| !talk.moves_sideways(line)) {
                self.view.left = 0;
            }
        }
    }

    /// Takes the cells of the window. The messages of a chat are as wide as it.
    pub fn set_width(&mut self, width: usize) {
        self.width = width;
        if self.room().is_some_and(|room| room.width() != width) {
            self.change_room(|room| room.set_width(width));
        }
    }

    /// The position at a row and a cell of the screen.
    pub fn position(&self, row: usize, cell: usize) -> usize {
        let line = self.view.top + row;
        let mut view = self.view;
        let start = match (&self.listing, &self.talk) {
            (Some(listing), _) => listing.start(line, self.width),
            (None, Some(talk)) => {
                view.left = if talk.moves_sideways(line) { view.left } else { 0 };
                talk.start(line, self.width)
            }
            (None, None) => 0,
        };
        view.position(self.document.text(), row, cell.saturating_sub(start))
    }

    pub fn mode(&self, is_active: bool) -> ModeLine {
        if let Some(listing) = &self.listing {
            return ModeLine {
                signs: mode::signs(false, !listing.is_typed(), !listing.new_names().is_empty()),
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
        if let Some(talk) = &self.talk {
            let is_list = matches!(**talk, Talk::Chats(_));
            return ModeLine {
                signs: mode::signs(false, is_list, false),
                name: talk.name().to_owned(),
                part: mode::part(self.view.top, self.view.rows, self.document.text().line_count()),
                is_active,
                ..ModeLine::default()
            };
        }
        let text = self.document.text();
        let place = text.place(self.cursor());
        let Kept { has_windows_line_ends, is_read_only } = self.kept;
        ModeLine {
            signs: mode::signs(has_windows_line_ends, is_read_only, self.is_modified()),
            name: self.label().to_owned(),
            part: mode::part(self.view.top, self.view.rows, text.line_count()),
            place: Some((place.line + 1, place.column + 1)),
            branch: self.branch.clone(),
            language: self.language.clone().unwrap_or_else(|| "Text".into()),
            errors: self.faults.iter().filter(|fault| fault.is_error).count(),
            chats: 0,
            is_active,
        }
    }

    /// The part of the text with the name at a position, or right before it.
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

    /// Where the letters begin that stand before a position. It is the position itself after a
    /// number or a sign.
    pub fn name_start(&self, position: usize) -> usize {
        let text = self.document.text();
        let line = text.slice(text.line_start(text.place(position).line)..position);
        let letters = line.chars().rev().take_while(|character| is_part(*character));
        let count = letters.clone().count();
        if letters.last().is_some_and(char::is_numeric) { position } else { position - count }
    }

    /// Whether a position is inside a comment or a text in quotes, as far as the colors tell.
    pub fn is_prose(&self, position: usize) -> bool {
        let text = self.document.text();
        let place = text.place(position);
        let is_around = |span: &&Span| {
            (span.start as usize) < place.column && place.column <= span.end as usize
        };
        let Some(span) = self.colors.line(place.line).iter().find(is_around) else { return false };
        let start = position - (place.column - span.start as usize);
        let before = text.slice(start..position);
        let goes_on = place.column < span.end as usize;
        match span.kind {
            Kind::Comment => goes_on || !before.ends_with("*/"),
            Kind::Text => {
                goes_on || before.chars().count() == 1 || !before.ends_with(['"', '\'', '`', '#'])
            }
            _ => false,
        }
    }

    /// Notes a change of the document, so that all that belongs to the text moves with it.
    pub fn follow(&mut self, change: &Change) {
        if let Some(listing) = &mut self.listing {
            listing.type_names(&self.document.text().to_string());
            return;
        }
        self.revision += 1;
        self.differences.follow(self.colors.text(), change);
        self.colors.change(change);
        move_faults(&mut self.faults, change);
        self.changes.push_back(change.clone());
        if self.changes.len() > OLD_CHANGES {
            self.changes.pop_front();
        }
    }

    /// The changes after a revision, if they are all still there.
    fn since(&self, revision: u64) -> Option<impl Iterator<Item = &Change>> {
        let newer = usize::try_from(self.revision.checked_sub(revision)?).ok()?;
        Some(self.changes.range(self.changes.len().checked_sub(newer)?..))
    }

    /// Where a position of an older text is today.
    pub fn moved(&self, position: usize, revision: u64, side: Side) -> Option<usize> {
        Some(self.since(revision)?.fold(position, |position, change| change.map(position, side)))
    }

    /// Moves a change of an older text to the text of today, as a whole or not at all.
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

    /// Takes the differences of the text after some number of changes. The host sends newer ones
    /// soon if the text has changed since.
    pub fn receive_differences(&mut self, revision: u64, differences: Vec<Difference>) {
        if revision == self.revision {
            self.differences.receive(differences);
        }
    }

    /// Takes the faults of the text after some number of changes.
    pub fn receive_faults(&mut self, revision: u64, mut faults: Vec<Fault>) {
        let newer = usize::try_from(self.revision.saturating_sub(revision)).unwrap_or(usize::MAX);
        let old = self.changes.len().saturating_sub(newer);
        for change in self.changes.range(old..) {
            move_faults(&mut faults, change);
        }
        faults.sort_by_key(|fault| (fault.start, !fault.is_error));
        self.faults = faults;
    }

    /// What is wrong on the line of the cursor.
    pub fn fault_here(&self) -> Option<String> {
        let text = self.document.text();
        let line = |position| text.place(position).line;
        let here = line(self.cursor());
        let mut faults = self.faults.iter();
        let fault = faults.find(|fault| (line(fault.start)..=line(fault.end)).contains(&here));
        fault.map(|fault| fault.message.lines().collect::<Vec<_>>().join(" "))
    }

    /// The start of the next fault after the cursor, or else of the first one.
    pub fn next_fault(&self) -> Option<Selection> {
        let head = self.cursor();
        let next = self.faults.iter().find(|fault| fault.start > head).or(self.faults.first());
        next.map(|fault| Selection::cursor(fault.start))
    }
}

/// Whether a character can be part of a name.
pub fn is_part(character: char) -> bool {
    character.is_alphanumeric() || character == '_'
}

fn move_faults(faults: &mut [Fault], change: &Change) {
    for fault in faults {
        fault.start = change.map(fault.start, Side::After);
        fault.end = change.map(fault.end, Side::Before).max(fault.start);
    }
}
