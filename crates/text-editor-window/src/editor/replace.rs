//! `replace`, which shows the new text beside each match before the change.
//!
//! The prompt for the old text is a search. The prompt for the new text has the matches that are left,
//! and its keys replace one of them, skip it or replace all.

use std::ops::Range;

use text_editor_interface::text::plain_name;
use text_editor_text::{
    Change, Edit, Match, Query, Replacement, Selection, Selections, Side, Text,
};

use super::prompts::{Prompt, Purpose};
use super::search::{Position, SWITCH, next_match};
use super::{CANCEL, Editor, Effect};
use crate::command::Command;
use crate::key::{Key, Name};
use crate::screen::{Hint, Row, cut};

/// The most cells of the old text in the label of the prompt.
const LONGEST: usize = 40;

/// A replacement in progress, which ends when its prompt closes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Replacing {
    query: Query,
    /// The ranges to which the replacement is limited, or none for the whole document.
    within: Vec<Range<usize>>,
    /// The position before the search.
    start: Position,
    /// The version of the document that `left` refers to.
    text: Text,
    /// The matches that are not replaced yet.
    left: Vec<Match>,
    /// The index of the match at the cursor.
    current: usize,
    /// The new text, or the reason why the input is not valid.
    new: Result<Replacement, String>,
    /// The number of replaced matches.
    count: usize,
}

impl Replacing {
    /// Maps the matches to the text after a change. A match that the change has edited is dropped.
    pub(super) fn follow(&mut self, change: &Change, new: &Text) {
        self.text = new.clone();
        let moved = |range: &Range<usize>| {
            let start = change.map(range.start, Side::After);
            start..change.map(range.end, Side::Before).max(start)
        };
        self.within = self.within.iter().map(moved).collect();
        let edits = change.edits();
        let is_edited = |range: &Range<usize>| {
            let next = edits.partition_point(|edit| edit.range.end <= range.start);
            edits.get(next).is_some_and(|edit| edit.range.start < range.end)
        };
        let before = self.left.iter().take(self.current);
        self.current -= before.filter(|found| is_edited(&found.range)).count();
        self.left.retain(|found| !is_edited(&found.range));
        for found in &mut self.left {
            found.range = moved(&found.range);
        }
        self.current = self.current.checked_rem(self.left.len()).unwrap_or(0);
    }
}

impl Editor {
    pub(super) const fn is_replacing(&self) -> bool {
        matches!(self.prompt, Some(Prompt { purpose: Purpose::Replace(_), .. }))
    }

    const fn replacing(&mut self) -> Option<&mut Replacing> {
        match &mut self.prompt {
            Some(Prompt { purpose: Purpose::Replace(own), .. }) => Some(own),
            _ => None,
        }
    }

    /// Whether the search is the first prompt of a replacement.
    pub(super) const fn is_for_replacement(&self) -> bool {
        match &self.prompt {
            Some(Prompt { purpose: Purpose::Search(search), .. }) => search.within.is_some(),
            _ => false,
        }
    }

    /// Whether a range of the file can change and is in one of the given ranges, if there are any.
    pub(super) fn can_replace(&self, range: &Range<usize>, within: &[Range<usize>]) -> bool {
        let has = |own: &Range<usize>| own.start <= range.start && range.end <= own.end;
        (within.is_empty() || within.iter().any(has))
            && self.document().accepts(&Edit::new(range.clone(), ""))
    }

    /// Opens the prompt for the old text. The selections limit the replacement.
    pub(super) fn ask_for_replacement(&mut self) {
        let end = self.document().text().len();
        if self.in_pane {
            self.message = SWITCH.into();
            return;
        }
        if !self.can_replace(&(end..end), &[]) {
            let is_listing = self.file().listing.is_some();
            let help = "Press C-x C-q to edit the names first";
            self.message = if is_listing { help } else { "This text cannot be changed" }.into();
            return;
        }
        let selections = self.document().selections().iter();
        let within: Vec<_> =
            selections.filter(|own| !own.is_empty()).map(Selection::range).collect();
        self.ask_for_search(true);
        self.marking = false;
        if let Some((search, _)) = self.search() {
            search.replace_within(within);
        }
        self.search_again();
    }

    /// Continues a search as a replacement of its matches.
    pub(super) fn replace_in_search(&mut self) {
        self.marking = false;
        let Some((search, input)) = self.search() else { return };
        let is_new = input.is_empty();
        search.replace_within(Vec::new());
        if is_new {
            self.search_again();
        } else {
            self.refresh_search();
            self.replace_found();
        }
    }

    /// Opens the prompt for the new text after a search has found the old one. Without a match, the
    /// search continues.
    pub(super) fn replace_found(&mut self) {
        self.repeat_last_search();
        self.refresh_search();
        let Some((search, input)) = self.search() else { return };
        if input.is_empty() {
            return;
        }
        let Some((query, current)) = search.query(&input.clone()).zip(search.current_range())
        else {
            return;
        };
        let Some(search) = self.close_search() else { return };
        self.end_searching();
        let label = format!("Replace {} with: ", cut(&plain_name(query.input()), LONGEST));
        let new = Replacement::new("", &query);
        let (within, start) = search.into_parts();
        let mut own = Replacing {
            query,
            within,
            start,
            text: Text::default(),
            left: Vec::new(),
            current: 0,
            new,
            count: 0,
        };
        self.find_left(&mut own, current.start);
        self.ask(label, Purpose::Replace(Box::new(own)));
        self.go_to_match();
    }

    /// Finds the matches in the present text. The current one is the first match after a position.
    fn find_left(&self, own: &mut Replacing, position: usize) {
        own.text = self.document().text().clone();
        own.left = own.query.matches(&own.text);
        own.left.retain(|found| self.can_replace(&found.range, &own.within));
        let ranges: Vec<_> = own.left.iter().map(|found| found.range.clone()).collect();
        own.current = next_match(&ranges, position, true).unwrap_or(0);
    }

    /// Finds the matches again after a change that [`Replacing::follow`] has not seen, such as a new
    /// version from the disk.
    pub(super) fn refresh_replacement(&mut self) {
        let text = self.document().text().clone();
        let head = self.file().cursor();
        let Some(own) = self.replacing().filter(|own| !own.text.is_same_version(&text)) else {
            return;
        };
        let mut own = own.clone();
        self.find_left(&mut own, head);
        if let Some(old) = self.replacing() {
            *old = own;
        }
    }

    /// Updates the matches after a change of the file.
    pub(super) fn follow_in_replacement(&mut self, change: &Change, old: &Text) {
        let (new, view) = (self.document().text().clone(), self.file().view.clone());
        if let Some(own) = self.replacing() {
            own.start.follow(change, old, &new, &view);
            own.follow(change, &new);
        }
    }

    /// Passes a key to the prompt for the new text.
    pub(super) fn press_in_replacement(&mut self, key: Key) -> Vec<Effect> {
        self.refresh_replacement();
        let command = self.keys.get([key].as_slice()).copied();
        match (key.name, command) {
            _ if key == CANCEL || key.name == Name::Escape => self.cancel_replacement(),
            (Name::Enter, _) => return self.replace_matches(key.control),
            (_, Some(Command::Search)) => self.skip_match(true),
            (_, Some(Command::SearchBackward)) => self.skip_match(false),
            (Name::Tab, _) if !key.shift => {
                self.paste_in_prompt("\t");
            }
            _ => {
                let effects = self.press_in_line(key);
                self.read_new_text();
                return effects;
            }
        }
        Vec::new()
    }

    /// Reads the new text again after a change of the input.
    pub(super) fn read_new_text(&mut self) {
        if let Some(Prompt { purpose: Purpose::Replace(own), input, .. }) = &mut self.prompt {
            own.new = Replacement::new(input, &own.query);
        }
    }

    fn skip_match(&mut self, is_forward: bool) {
        let Some(own) = self.replacing() else { return };
        let count = own.left.len();
        let step = if is_forward { 1 } else { count.saturating_sub(1) };
        own.current = (own.current + step).checked_rem(count).unwrap_or(0);
        self.go_to_match();
    }

    /// Moves the cursor to the start of the current match.
    fn go_to_match(&mut self) {
        let Some(own) = self.replacing() else { return };
        let Some(range) = own.left.get(own.current).map(|found| found.range.clone()) else {
            return;
        };
        self.reach(None, Some(Selection { anchor: range.end, head: range.start }));
    }

    /// Replaces the current match and moves to the next one, or replaces all that are left. The prompt
    /// closes after the last one.
    fn replace_matches(&mut self, is_for_all: bool) -> Vec<Effect> {
        let Some(own) = self.replacing() else { return Vec::new() };
        let Ok(new) = own.new.clone() else { return Vec::new() };
        let chosen = if is_for_all { 0..own.left.len() } else { own.current..own.current + 1 };
        let chosen = own.left.get(chosen).unwrap_or_default();
        let edits = chosen.iter().map(|found| Edit::new(found.range.clone(), new.for_match(found)));
        let Ok(change) = Change::new(edits.collect()) else { return Vec::new() };
        let last = chosen.last().map(|found| found.range.end);
        let count = chosen.len();
        if !change.edits().iter().all(|edit| self.document().accepts(edit)) {
            self.set_problem("A line break is not possible here");
            return Vec::new();
        }
        let effects = self.change(self.current, &change, None);
        let Some(own) = self.replacing() else { return effects };
        own.count += count;
        if !own.left.is_empty() {
            self.go_to_match();
            return effects;
        }
        let start = own.start.clone();
        if is_for_all {
            self.reach(Some(&start), None);
            let head = self.file().cursor();
            self.file_mut().document.select(&Selections::new(vec![Selection::cursor(head)]));
        } else if let Some(last) = last {
            let head = change.map(last, Side::After);
            self.reach(None, Some(Selection::cursor(head)));
        }
        self.end_replacement();
        effects
    }

    fn set_problem(&mut self, problem: &str) {
        if let Some(own) = self.replacing() {
            own.new = Err(problem.to_owned());
        }
    }

    /// Closes the prompt and returns to the start.
    fn cancel_replacement(&mut self) {
        if let Some(own) = self.close_replacement() {
            self.reach(Some(&own.start), None);
        }
    }

    /// Closes the prompt with the cursor at its present place, and saves the start for `go-back`.
    pub(super) fn end_replacement(&mut self) {
        if let Some(own) = self.close_replacement() {
            self.save_jump(own.start.head());
        }
    }

    /// Closes the prompt and shows the number of replaced matches.
    pub(super) fn close_replacement(&mut self) -> Option<Box<Replacing>> {
        let Some(Prompt { purpose: Purpose::Replace(own), .. }) =
            self.prompt.take_if(|prompt| matches!(prompt.purpose, Purpose::Replace(_)))
        else {
            return None;
        };
        match own.count {
            0 => {}
            1 => self.message = "Replaced one match".into(),
            count => self.message = format!("Replaced {count} matches"),
        }
        Some(own)
    }

    /// Returns the keys of the prompt for the new text.
    pub(super) fn hint_of_replacement(&self) -> Option<Hint> {
        let Some(Prompt { purpose: Purpose::Replace(own), .. }) = &self.prompt else { return None };
        (own.new.is_ok() && !own.left.is_empty()).then(|| Hint {
            about: "RET replace, C-RET all, C-s skip".into(),
            place: 1,
            count: 1,
            has_pane: true,
            ..Hint::default()
        })
    }

    /// Returns the number of the current match and of all matches that are left, or the problem of the
    /// input.
    pub(super) fn note_of_replacement(&self) -> Option<String> {
        let Some(Prompt { purpose: Purpose::Replace(own), .. }) = &self.prompt else { return None };
        Some(match &own.new {
            Err(problem) => problem.clone(),
            Ok(_) if own.left.is_empty() => "No match".into(),
            Ok(_) => format!("{} of {}", own.current + 1, own.left.len()),
        })
    }

    /// Adds the matches to the rows of the file, each with its new text after it.
    pub(super) fn mark_replaced(&self, rows: &mut [Row]) {
        let Some(Prompt { purpose: Purpose::Replace(own), .. }) = &self.prompt else { return };
        let text = self.document().text();
        let Some((first, last)) = rows.first().zip(rows.last()) else { return };
        let shown = first.range(text).start..last.range(text).end;
        if self.in_pane || !own.text.is_same_version(text) {
            return;
        }
        let start = own.left.partition_point(|found| found.range.end <= shown.start);
        let count = own.left[start..].partition_point(|found| found.range.start <= shown.end);
        let left = &own.left[start..start + count];
        let ranges: Vec<_> = left.iter().map(|found| found.range.clone()).collect();
        let file = self.file();
        file.mark_found(rows, &ranges, own.current.checked_sub(start));
        let new = |index: usize| {
            let new = own.new.as_ref().ok()?;
            Some(new.for_match(&left[index]).replace('\n', "\\n").replace('\t', "    "))
        };
        for row in rows.iter_mut().filter(|row| !row.found.is_empty()) {
            let end = row.range(text).end;
            row.show_replaced(file.room(), |index| {
                // A match over several rows has its new text in the last one.
                if ranges[index].end <= end { new(index) } else { None }
            });
        }
    }
}
