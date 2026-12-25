use std::collections::VecDeque;
use std::ops::Range;

use text_editor_protocol::{CellResult, Difference, Fault, FileId, Kind, Span};
use text_editor_text::{Change, Document, Edit, Selection, Side, Text};

use crate::colors::Colors;
use crate::differences::Differences;
use crate::mode::{self, ModeLine};
use crate::results::{Heights, Results};
use crate::screen::{Anchor, Row, View};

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
    pub document: Document,
    pub view: View,
    /// The next screen shows the place of the cursor.
    pub follows: bool,
    pub colors: Colors,
    pub faults: Vec<Fault>,
    differences: Differences,
    pub results: Results,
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

    pub fn id(&self) -> Option<FileId> {
        self.host.as_ref().map(|host| host.file)
    }

    pub fn path(&self) -> &str {
        self.host.as_ref().map_or("", |host| &host.path)
    }

    /// The last part of the path.
    pub fn name(&self) -> &str {
        self.path().rsplit(['/', '\\']).next().unwrap_or_default()
    }

    /// What the user reads in a list of files.
    pub fn label(&self) -> &str {
        if self.host.is_some() { self.name() } else { "*scratch*" }
    }

    pub fn not_saved(&self) -> String {
        match self.host {
            Some(_) => format!("{} is not saved", self.name()),
            None => "*scratch* is not saved".into(),
        }
    }

    pub const fn is_modified(&self) -> bool {
        self.revision != self.saved
    }

    /// Whether the user saved the file and the host does not know it yet.
    pub const fn waits_to_be_written(&self) -> bool {
        matches!(self.saving, Some(Saving::Formatting | Saving::Writing { again: true }))
    }

    pub fn cursor(&self) -> usize {
        self.document.selections().primary().head
    }

    pub fn heights(&self) -> Heights {
        self.results.heights(self.document.text())
    }

    /// The rows with some numbers, of the text and of the results.
    pub fn rows(&self, shown: Range<usize>, heights: &Heights) -> Vec<Row> {
        let text = self.document.text();
        let count = heights.count(text.line_count());
        let shown = shown.start.min(count)..shown.end.min(count);
        if shown.is_empty() {
            return Vec::new();
        }
        let (first, below) = heights.line(shown.start);
        let lines = first + usize::from(below > 0)..heights.line(shown.end - 1).0 + 1;
        let Self { view, document, colors, faults, differences, results, .. } = self;
        let lines = view.rows(lines, document, colors, faults, differences);
        view.with_results(shown, lines, text, results, heights)
    }

    pub fn anchor(&self) -> Anchor {
        self.view.anchor(&self.document, &self.heights())
    }

    pub fn hold(&mut self, anchor: Anchor) {
        let heights = self.heights();
        self.view.hold(anchor, self.document.text(), &heights);
    }

    pub fn mode(&self, is_active: bool) -> ModeLine {
        let text = self.document.text();
        let place = text.place(self.cursor());
        let Kept { has_windows_line_ends, is_read_only } = self.kept;
        let (heights, rows) = (self.heights(), self.view.rows);
        let language = self.language.as_deref().unwrap_or("Text");
        let state = if self.results.runs() { ":run" } else { "" };
        ModeLine {
            signs: mode::signs(has_windows_line_ends, is_read_only, self.is_modified()),
            name: self.label().to_owned(),
            part: mode::part(self.view.first(&heights), rows, heights.count(text.line_count())),
            place: Some((place.line + 1, place.column + 1)),
            branch: self.branch.clone(),
            language: format!("{language}{state}"),
            errors: self.faults.iter().filter(|fault| fault.is_error).count(),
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
        self.revision += 1;
        self.differences.follow(self.colors.text(), change);
        self.colors.change(change);
        move_faults(&mut self.faults, change);
        self.results.follow(change);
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

    /// The changes after a revision, as far as they are still there.
    fn latest(&self, revision: u64) -> impl Iterator<Item = &Change> {
        let newer = usize::try_from(self.revision.saturating_sub(revision)).unwrap_or(usize::MAX);
        self.changes.range(self.changes.len().saturating_sub(newer)..)
    }

    /// Takes the results of the text after some number of changes, and says whether the screen
    /// moves to show one.
    pub fn receive_results(&mut self, revision: u64, results: Vec<CellResult>) -> bool {
        let anchor = self.anchor();
        let mut results = Results::new(results);
        self.latest(revision).for_each(|change| results.follow(change));
        self.results = results;
        self.hold(anchor);
        let heights = self.heights();
        self.view.reveal(&self.document, &heights)
    }

    /// Takes the faults of the text after some number of changes.
    pub fn receive_faults(&mut self, revision: u64, mut faults: Vec<Fault>) {
        self.latest(revision).for_each(|change| move_faults(&mut faults, change));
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
