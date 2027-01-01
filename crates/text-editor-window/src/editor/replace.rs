//! `replace`, which shows the new text beside each match before the change.
//!
//! The prompt for the old text is a search. The prompt for the new text has the matches that are left,
//! and its keys replace one of them, skip it, leave it out or replace all. For the files of the project,
//! the matches are those in the results of a search.

use std::collections::BTreeMap;
use std::ops::Range;

use text_editor_interface::text::plain_name;
use text_editor_text::{
    Change, Edit, Match, Query, Replacement, Selection, Selections, Side, Text,
};

use super::project_search::Before;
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
    /// The number of replaced matches in each file, by its number in the results of a search.
    files: BTreeMap<usize, usize>,
    /// Whether only the matches of the search in the project are replaced.
    is_in_project: bool,
    /// Whether the replacement itself changes the file at the moment.
    is_writing: bool,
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

    /// Adds the matches that a change from another source, such as another program, has brought. `all`
    /// has each match in the present text, also the replaced ones and those that the user left out.
    fn add(&mut self, all: Vec<Match>, change: &Change) {
        let edits = change.edits().iter();
        let changed: Vec<_> = edits
            .map(|edit| {
                change.map(edit.range.start, Side::Before)..change.map(edit.range.end, Side::After)
            })
            .collect();
        for found in all {
            let Range { start, end } = found.range;
            let next = changed.partition_point(|range| range.end < start);
            let is_new = changed.get(next).is_some_and(|range| range.start <= end);
            let place = self.left.partition_point(|own| own.range.end <= start);
            let is_free = self.left.get(place).is_none_or(|own| end <= own.range.start);
            if is_new && is_free {
                self.current += usize::from(place <= self.current && !self.left.is_empty());
                self.left.insert(place, found);
            }
        }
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
        // In the results of a search, the last line can be one that its file no longer has.
        if self.file().results.is_none() && !self.can_replace(&(end..end), &[]) {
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
        let (within, start) = search.into_parts();
        self.ask_for_new_text(query, within, start, current.start, false);
    }

    /// Opens the prompt for the new text at the first match after a position.
    pub(super) fn ask_for_new_text(
        &mut self,
        query: Query,
        within: Vec<Range<usize>>,
        start: Position,
        position: usize,
        is_in_project: bool,
    ) {
        let label = format!("Replace {} with: ", cut(&plain_name(query.input()), LONGEST));
        let mut own = Replacing {
            new: Replacement::new("", &query),
            query,
            within,
            start,
            text: Text::default(),
            left: Vec::new(),
            current: 0,
            count: 0,
            files: BTreeMap::new(),
            is_in_project,
            is_writing: false,
        };
        self.find_left(&mut own, position);
        self.ask(label, Purpose::Replace(Box::new(own)));
        self.go_to_match();
    }

    /// Returns the ranges of the current file that a replacement searches, each by itself.
    pub(super) fn searched_ranges(&self, within: &[Range<usize>]) -> Vec<Range<usize>> {
        let file = self.file();
        match &file.results {
            _ if !within.is_empty() => within.to_vec(),
            Some(results) => results.ranges(),
            None => std::iter::once(0..file.document.text().len()).collect(),
        }
    }

    /// Finds the matches in the present text. The current one is the first match after a position.
    fn find_left(&self, own: &mut Replacing, position: usize) {
        own.text = self.document().text().clone();
        own.left = own.query.matches_in(&own.text, &self.searched_ranges(&own.within));
        own.left.retain(|found| self.can_replace(&found.range, &own.within));
        if let Some(results) = self.file().results.as_ref().filter(|_| own.is_in_project) {
            let known = results.matches();
            own.left.retain(|found| {
                known.binary_search_by_key(&found.range.start, |range| range.start).is_ok()
            });
        }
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
        let Some(own) = self.replacing() else { return };
        own.start.follow(change, old, &new, &view);
        own.follow(change, &new);
        if own.is_writing {
            return;
        }
        let mut all = own.clone();
        self.find_left(&mut all, 0);
        if let Some(own) = self.replacing() {
            own.add(all.left, change);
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
            (Name::Character('k'), _) if key.alt && !key.control => self.leave_match_out(),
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

    /// Leaves the current match as it is, also when all others are replaced.
    fn leave_match_out(&mut self) {
        let Some(own) = self.replacing() else { return };
        if own.current < own.left.len() {
            own.left.remove(own.current);
        }
        match own.current.checked_rem(own.left.len()) {
            Some(current) => {
                own.current = current;
                self.go_to_match();
            }
            None => self.end_replacement(),
        }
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
        let Some(own) = self.replacing().filter(|own| !own.left.is_empty()) else {
            return Vec::new();
        };
        let Ok(new) = own.new.clone() else { return Vec::new() };
        let chosen = if is_for_all { 0..own.left.len() } else { own.current..own.current + 1 };
        let chosen = own.left.get(chosen).unwrap_or_default();
        let edits = chosen.iter().map(|found| Edit::new(found.range.clone(), new.for_match(found)));
        let Ok(change) = Change::new(edits.collect()) else { return Vec::new() };
        let last = chosen.last().map(|found| found.range.end);
        let count = chosen.len();
        let places = change.edits().iter().map(|edit| edit.range.start);
        let results = self.file().results.as_ref();
        let files: Vec<_> = results.map_or_default(|results| {
            places.filter_map(|start| Some(results.place_of(start)?.0)).collect()
        });
        if !change.edits().iter().all(|edit| self.document().accepts(edit)) {
            self.set_problem("A line break is not possible here");
            return Vec::new();
        }
        self.set_writing(true);
        let effects = self.change(self.current, &change, None);
        self.set_writing(false);
        let Some(own) = self.replacing() else { return effects };
        own.count += count;
        for file in files {
            *own.files.entry(file).or_default() += 1;
        }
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

    fn set_writing(&mut self, is_writing: bool) {
        if let Some(own) = self.replacing() {
            own.is_writing = is_writing;
        }
    }

    fn set_problem(&mut self, problem: &str) {
        if let Some(own) = self.replacing() {
            own.new = Err(problem.to_owned());
        }
    }

    /// Closes the prompt and returns to the start. Before the first change in the project, the window
    /// looks as before the search again.
    fn cancel_replacement(&mut self) {
        let before = std::mem::take(&mut self.before);
        match self.close_replacement() {
            Some(own) if own.is_in_project && own.count == 0 => self.leave_results(before),
            Some(own) => self.reach(Some(&own.start), None),
            None => {}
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
        if own.is_in_project {
            self.before = Before::default();
        }
        let is_refused = |file: &&usize| self.unchanged.entries.contains(*file);
        let refused: Vec<_> = own.files.keys().filter(is_refused).collect();
        let count = own.count - refused.iter().map(|file| own.files[*file]).sum::<usize>();
        if count > 0 {
            let noun = if count == 1 { "match" } else { "matches" };
            let count = if count == 1 { "one".into() } else { count.to_string() };
            let place = match own.files.len() - refused.len() {
                0 => String::new(),
                1 => " in one file".into(),
                files => format!(" in {files} files"),
            };
            let mut rest = self.unchanged.message();
            if rest.is_empty() && own.is_in_project && self.has_cut_results() {
                rest = "The project has more".into();
            }
            let end = if rest.is_empty() { "" } else { ". " };
            self.message = format!("Replaced {count} {noun}{place}{end}{rest}");
        }
        Some(own)
    }

    /// Returns the keys of the prompt for the new text.
    pub(super) fn hint_of_replacement(&self) -> Option<Hint> {
        let Some(Prompt { purpose: Purpose::Replace(own), .. }) = &self.prompt else { return None };
        (own.new.is_ok() && !own.left.is_empty()).then(|| Hint {
            about: "RET replace, C-RET all, C-s next, M-k leave out".into(),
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
        let more = if own.is_in_project && self.has_cut_results() { "+" } else { "" };
        Some(match &own.new {
            Err(problem) => problem.clone(),
            Ok(_) if own.left.is_empty() => "No match".into(),
            Ok(_) => format!("{} of {}{more}", own.current + 1, own.left.len()),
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
