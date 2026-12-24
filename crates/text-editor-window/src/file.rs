use std::collections::VecDeque;
use std::ops::Range;

use text_editor_protocol::{Fault, FileId};
use text_editor_text::{Change, Document, Edit, Selection, Side, Text};

use crate::colors::Colors;
use crate::screen::View;

/// How many changes stay for answers that arrive late.
const OLD_CHANGES: usize = 1000;

#[derive(Clone, Debug)]
struct Host {
    file: FileId,
    path: String,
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

fn meet(edit: &Edit, later: &Edit) -> bool {
    edit.range.start <= later.range.end && later.range.start <= edit.range.end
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
    /// The number of changes so far.
    pub revision: u64,
    pub saved: u64,
    pub saving: Option<Saving>,
    /// The turn in which the file was shown last.
    pub shown: u64,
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

    pub const fn is_modified(&self) -> bool {
        self.revision != self.saved
    }

    pub fn cursor(&self) -> usize {
        self.document.selections().primary().head
    }

    /// The part of the text with the name at a position, or right before it.
    pub fn name_at(&self, position: usize) -> Option<Range<usize>> {
        let text = self.document.text();
        let place = text.place(position);
        let line: Vec<char> = text.line(place.line)?.chars().collect();
        let is_part = |character: &&char| character.is_alphanumeric() || **character == '_';
        let (before, after) = line.split_at_checked(place.column)?;
        let before = before.iter().rev().take_while(is_part).count();
        let after = after.iter().take_while(is_part).count();
        let first = line.get(place.column - before).filter(is_part)?;
        (!first.is_numeric()).then_some(position - before..position + after)
    }

    /// Notes a change of the document, so that all that belongs to the text moves with it.
    pub fn follow(&mut self, change: &Change) {
        self.revision += 1;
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
    pub fn today(&self, change: &Change, revision: u64) -> Option<Change> {
        let mut edits = change.edits().to_vec();
        for later in self.since(revision)? {
            for edit in &mut edits {
                if later.edits().iter().any(|later| meet(edit, later)) {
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

fn move_faults(faults: &mut [Fault], change: &Change) {
    for fault in faults {
        fault.start = change.map(fault.start, Side::After);
        fault.end = change.map(fault.end, Side::Before).max(fault.start);
    }
}
