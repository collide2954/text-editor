//! The incremental search in the document with the keyboard focus, and `go-to-line`.

use std::ops::Range;

use text_editor_protocol::FileId;
use text_editor_text::{Change, Document, Place, Query, Selection, Selections, Side, Text};

use super::disk::with_their_lines;
use super::prompts::{Prompt, Purpose};
use super::reading::Focused;
use super::{CANCEL, Editor, Effect};
use crate::command::Command;
use crate::documentation::rest_of_word;
use crate::key::{Key, Name};
use crate::screen::{Row, View};

/// The selections and the scroll position of a document.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Position {
    selections: Selections,
    view: View,
}

impl Position {
    /// Returns the position of the main cursor.
    pub(super) fn head(&self) -> usize {
        self.selections.primary().head
    }

    /// Updates the position after a change of the document from `old` to `new`, which `now` shows.
    pub(super) fn follow(&mut self, change: &Change, old: &Text, new: &Text, now: &View) {
        let Self { selections, view } = self;
        view.keep_row(selections.primary().head, change, [old, new], now);
        *selections = with_their_lines(selections, old, change);
    }

    pub(super) fn of(document: &Document, view: &View) -> Self {
        Self { selections: document.selections().clone(), view: view.clone() }
    }

    fn restore(&self, document: &mut Document, view: &mut View) {
        document.select(&self.selections);
        view.restore(&self.view, document.text());
    }
}

/// A search in progress, which ends when its prompt closes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Search {
    is_forward: bool,
    is_regex: bool,
    /// The position before the search, which a canceled search restores.
    start: Position,
    /// The position that a changed input is searched from. This is the start of the search, or the
    /// last match that `search` or `search-backward` moved to.
    origin: Position,
    /// The range of the match at `origin`, or the cursor if the search has just started.
    from: Range<usize>,
    /// The version of the document that `matches` refers to.
    text: Text,
    matches: Vec<Range<usize>>,
    /// The index of the match at the cursor.
    current: Option<usize>,
    /// The reason why the input cannot be searched, such as an error in a regular expression.
    problem: Option<String>,
    /// The ranges to which a replacement is limited, or none for the whole document. In a plain search,
    /// this is `None`.
    pub(super) within: Option<Vec<Range<usize>>>,
}

/// The input of the last search, for the next one with an empty input.
#[derive(Clone, Debug)]
pub(super) struct LastSearch {
    pub input: String,
    pub is_regex: bool,
    pub is_forward: bool,
}

/// Returns the index of the first match at a position or after it, or of the last one before it. The
/// search wraps around at the ends of the document.
pub(super) fn next_match(
    matches: &[Range<usize>],
    position: usize,
    is_forward: bool,
) -> Option<usize> {
    let before = matches.partition_point(|range| range.start < position);
    let next = if is_forward { before } else { before + matches.len().saturating_sub(1) };
    next.checked_rem(matches.len())
}

impl Search {
    fn new(is_forward: bool, document: &Document, view: &View) -> Self {
        let start = Position::of(document, view);
        let head = document.selections().primary().head;
        Self {
            is_forward,
            is_regex: false,
            origin: start.clone(),
            start,
            from: head..head,
            text: document.text().clone(),
            matches: Vec::new(),
            current: None,
            problem: None,
            within: None,
        }
    }

    /// Changes the search into the first prompt of a replacement.
    pub(super) fn replace_within(&mut self, within: Vec<Range<usize>>) {
        if let Some(first) = within.first() {
            self.from = first.start..first.start;
        }
        (self.is_forward, self.within) = (true, Some(within));
    }

    /// Returns the ranges of a replacement and the position before the search.
    pub(super) fn into_parts(self) -> (Vec<Range<usize>>, Position) {
        (self.within.unwrap_or_default(), self.start)
    }

    fn label(&self) -> &'static str {
        if let Some(within) = &self.within {
            return match (self.is_regex, within.is_empty()) {
                (false, true) => "Replace: ",
                (true, true) => "Replace regex: ",
                (false, false) => "Replace in selection: ",
                (true, false) => "Replace regex in selection: ",
            };
        }
        match (self.is_regex, self.is_forward) {
            (false, true) => "Search: ",
            (false, false) => "Search backward: ",
            (true, true) => "Regex search: ",
            (true, false) => "Regex search backward: ",
        }
    }

    /// Returns the text at the right end of the minibuffer.
    fn note(&self, input: &str) -> String {
        match &self.problem {
            Some(problem) => problem.clone(),
            None if input.is_empty() => String::new(),
            None if self.matches.is_empty() => "No match".into(),
            None => {
                let place = self.current.map_or(0, |current| current + 1);
                format!("{place} of {}", self.matches.len())
            }
        }
    }

    /// Returns the query for the input, unless the input is empty or not valid.
    pub(super) fn query(&mut self, input: &str) -> Option<Query> {
        self.problem = None;
        if input.is_empty() {
            return None;
        }
        Query::new(input, self.is_regex).map_err(|problem| self.problem = Some(problem)).ok()
    }

    /// Selects the first match after `from`, or before it in a backward search.
    fn seek(&mut self) {
        let from = if self.is_forward { self.from.start } else { self.from.end };
        self.current = next_match(&self.matches, from, self.is_forward);
    }

    /// Searches from the character at a position, but not for a match that starts there.
    pub(super) const fn start_at(&mut self, position: usize) {
        self.from = position + 1..position;
    }

    /// Selects the next or the previous match, and wraps around at the ends of the document.
    fn step(&mut self) {
        let count = self.matches.len();
        let step = if self.is_forward { 1 } else { count.saturating_sub(1) };
        match self.current {
            Some(current) => self.current = (current + step).checked_rem(count),
            None => self.seek(),
        }
    }

    pub(super) fn current_range(&self) -> Option<Range<usize>> {
        self.matches.get(self.current?).cloned()
    }

    /// Returns the current match as a selection. The cursor is at its end, or at its start in a
    /// backward search.
    fn current_match(&self) -> Option<Selection> {
        let Range { start, end } = self.current_range()?;
        let (anchor, head) = if self.is_forward { (start, end) } else { (end, start) };
        Some(Selection { anchor, head })
    }

    /// Updates the saved positions and the current match after a change of the document from `old` to
    /// `new`, which `now` shows. The other matches are updated later by [`Editor::refresh_search`].
    fn follow(&mut self, change: &Change, old: &Text, new: &Text, now: &View) {
        for position in [&mut self.start, &mut self.origin] {
            position.follow(change, old, new, now);
        }
        let current = self.current.and_then(|current| self.matches.get_mut(current));
        let within = self.within.iter_mut().flatten();
        for range in current.into_iter().chain([&mut self.from]).chain(within) {
            let start = change.map(range.start, Side::After);
            *range = start..change.map(range.end, Side::Before).max(start);
        }
    }

    /// Moves the saved positions after the document was replaced. `moved` maps a position in the old
    /// document to the new one.
    pub(super) fn relocate(&mut self, moved: impl Fn(usize) -> usize) {
        for Position { selections, .. } in [&mut self.start, &mut self.origin] {
            *selections = selections.map(|Selection { anchor, head }| Selection {
                anchor: moved(anchor),
                head: moved(head),
            });
        }
        self.from = moved(self.from.start)..moved(self.from.end);
    }
}

impl Editor {
    /// Returns the document with the keyboard focus, for a search and `go-to-line`. Returns `None` in
    /// the terminal, which does not support them.
    pub(super) fn searched(&mut self) -> Option<Focused<'_>> {
        let has_document = !self.in_pane || self.in_documentation() && self.covering().is_some();
        has_document.then(|| self.focused())
    }

    /// Returns the search in progress and its input.
    pub(super) fn search(&mut self) -> Option<(&mut Search, &mut String)> {
        match &mut self.prompt {
            Some(Prompt { purpose: Purpose::Search(search), input, .. }) => Some((search, input)),
            _ => None,
        }
    }

    pub(super) const fn is_searching(&self) -> bool {
        matches!(self.prompt, Some(Prompt { purpose: Purpose::Search(_), .. }))
    }

    pub(super) fn ask_for_search(&mut self, is_forward: bool) {
        let Some(Focused { document, view, .. }) = self.searched() else {
            self.message = SWITCH.into();
            return;
        };
        // The cursor can be outside the view after a turn of the mouse wheel.
        view.follow(document);
        let search = Search::new(is_forward, document, view);
        self.ask(search.label().into(), Purpose::Search(Box::new(search)));
    }

    /// Passes a key to the search. The key of any other command ends the search and then runs its
    /// command.
    pub(super) fn press_in_search(&mut self, key: Key) -> Vec<Effect> {
        let command = self.keys.get([key].as_slice()).copied();
        match (key.name, key.typed(), command) {
            _ if key == CANCEL || key.name == Name::Escape => self.cancel_search(),
            (Name::Enter, _, _) if self.is_for_replacement() => self.replace_found(),
            (Name::Enter, _, _) => return self.finish_search(),
            (_, _, Some(Command::Replace)) if !self.in_pane => self.replace_in_search(),
            (_, _, Some(Command::Search)) => self.step_search(true),
            (_, _, Some(Command::SearchBackward)) => self.step_search(false),
            (_, _, Some(Command::Paste)) => return vec![Effect::Paste],
            (_, _, Some(Command::Cut)) => self.add_word(),
            (Name::Character('r'), _, _) if key.alt && !key.control => self.toggle_regex(),
            (Name::Backspace, _, _) => self.change_search(|input| {
                input.pop();
            }),
            (Name::Tab, _, _) if !key.shift => self.change_search(|input| input.push('\t')),
            (_, Some(character), _) => self.change_search(|input| input.push(character)),
            _ => {
                let mut effects = self.leave_search();
                effects.extend(self.press_one(key));
                return effects;
            }
        }
        Vec::new()
    }

    fn change_search(&mut self, change: impl FnOnce(&mut String)) {
        if let Some((_, input)) = self.search() {
            change(input);
        }
        self.search_again();
    }

    /// Searches for a changed input from the origin of the search, and moves the cursor to the
    /// match. Without a match, the cursor returns to the origin. Does nothing in another prompt.
    pub(super) fn search_again(&mut self) {
        if !self.is_searching() {
            return;
        }
        self.find_matches();
        let Some((search, _)) = self.search() else { return };
        search.seek();
        let (origin, found) = (search.origin.clone(), search.current_match());
        self.reach(Some(&origin), found);
        self.update_label();
    }

    /// Moves to the next match, or to the previous one in a backward search. An empty input is
    /// replaced by the last search.
    fn step_search(&mut self, is_forward: bool) {
        self.refresh_search();
        if let Some((search, _)) = self.search() {
            search.is_forward = is_forward;
        }
        if self.repeat_last_search() {
            return;
        }
        let Some((search, _)) = self.search() else { return };
        search.step();
        if let Some(found) = search.current_match() {
            search.from = found.range();
            self.reach(None, Some(found));
            let origin = self.searched();
            let origin = origin.map(|focused| Position::of(focused.document, focused.view));
            if let (Some((search, _)), Some(origin)) = (self.search(), origin) {
                search.origin = origin;
            }
        }
        self.update_label();
    }

    /// Replaces an empty input with the last search, and returns whether there was one.
    pub(super) fn repeat_last_search(&mut self) -> bool {
        let last = self.last_search.clone();
        let Some((search, input)) = self.search() else { return false };
        if !input.is_empty() {
            return false;
        }
        let Some(last) = last else {
            search.problem = Some(NO_SEARCH.into());
            return false;
        };
        (*input, search.is_regex) = (last.input, last.is_regex);
        self.search_again();
        true
    }

    fn toggle_regex(&mut self) {
        if let Some((search, _)) = self.search() {
            search.is_regex = !search.is_regex;
        }
        self.search_again();
    }

    /// Adds the rest of the word at the match to the input, or the rest of the line if no word
    /// follows in it. The added text is lowercase if the search ignores the case.
    fn add_word(&mut self) {
        self.refresh_search();
        let Some(Focused { document, .. }) = self.searched() else { return };
        let (text, cursor) = (document.text().clone(), document.selections().primary().head);
        let Some((search, _)) = self.search() else { return };
        let start = search.current_range().map_or(cursor, |range| range.end);
        let covering = self.covering().filter(|_| self.in_documentation());
        let (mut word, range) = if let Some(covering) = covering {
            covering.rest_of_word(start)
        } else {
            let range = rest_of_word(&text, start);
            (text.slice(range.clone()), range)
        };
        let Some((search, input)) = self.search() else { return };
        if input.is_empty() {
            // Otherwise a backward search would skip the word at the cursor.
            search.from = range;
        }
        let lower = word.to_lowercase();
        // The two lowercase characters of `İ` do not match it, so a word with it keeps its case.
        let is_same_length = lower.chars().count() == word.chars().count();
        if is_same_length && !Query::is_case_sensitive(input, search.is_regex) {
            word = lower;
        }
        input.push_str(&if search.is_regex { Query::escape(&word) } else { word });
        self.search_again();
    }

    fn update_label(&mut self) {
        if let Some(prompt) = &mut self.prompt
            && let Purpose::Search(search) = &prompt.purpose
        {
            prompt.label = search.label().into();
        }
    }

    /// Finds the matches again if the document has changed, for example because it was formatted.
    /// The current match stays the same, and the cursor does not move.
    pub(super) fn refresh_search(&mut self) {
        if !self.is_searching() {
            return;
        }
        let Some(Focused { document, .. }) = self.searched() else { return };
        let text = document.text().clone();
        let Some((search, _)) = self.search() else { return };
        if !search.text.is_same_version(&text) {
            let old = search.current_range();
            self.find_matches();
            let Some((search, _)) = self.search() else { return };
            search.current = old
                .and_then(|old| search.matches.iter().position(|range| range.start == old.start));
        }
    }

    /// Finds all matches of the input in the present version of the document.
    fn find_matches(&mut self) {
        let Some(Focused { document, .. }) = self.searched() else { return };
        let text = document.text().clone();
        let Some((search, input)) = self.search() else { return };
        let within = search.within.clone();
        let query = search.query(&input.clone());
        let matches = query.map_or_default(|query| match within {
            Some(within) => {
                let mut matches = query.find_in(&text, &self.searched_ranges(&within));
                matches.retain(|range| self.can_replace(range, &within));
                matches
            }
            None => self.matches(&query),
        });
        if let Some((search, _)) = self.search() {
            (search.text, search.matches) = (text, matches);
        }
    }

    /// Returns the matches in the document with the keyboard focus.
    pub(super) fn matches(&self, query: &Query) -> Vec<Range<usize>> {
        match self.covering().filter(|_| self.in_documentation()) {
            Some(covering) => covering.find(query),
            None => query.find(self.document().text()),
        }
    }

    /// Updates the saved positions of a search in the file after a change of the file. `old` is the
    /// text before the change.
    pub(super) fn follow_in_search(&mut self, change: &Change, old: &Text) {
        let (new, view) = (self.document().text().clone(), self.file().view.clone());
        if !self.in_pane
            && let Some((search, _)) = self.search()
        {
            search.follow(change, old, &new, &view);
        }
        self.follow_in_replacement(change, old);
    }

    /// Returns the number of matches or the problem of the search or the replacement, for the
    /// minibuffer.
    pub(super) fn search_note(&mut self) -> String {
        if let Some(note) = self.note_of_replacement() {
            return note;
        }
        if let Some(note) = self.note_of_project_search() {
            return note;
        }
        self.search().map_or_default(|(search, input)| search.note(input))
    }

    /// Adds the matches of the search to the rows of the file.
    pub(super) fn mark_matches(&self, rows: &mut [Row]) {
        if let Some(Prompt { purpose: Purpose::Search(search), .. }) = &self.prompt
            && !self.in_pane
        {
            self.file().mark_found(rows, &search.matches, search.current);
        }
    }

    /// Adds the matches of the search to the rows of the read-only document.
    pub(super) fn mark_matches_in_pane(&self, rows: &mut [Row]) {
        if let Some(Prompt { purpose: Purpose::Search(search), .. }) = &self.prompt
            && let Some(covering) = self.covering().filter(|_| self.in_documentation())
        {
            covering.mark_found(rows, &search.matches, search.current);
        }
    }

    /// Ends the search with the cursor at the match, and saves the start for `go-back`. Also closes
    /// the prompts of `replace` and `go-to-letters`.
    pub(super) fn end_search(&mut self) {
        if let Some(search) = self.close_search() {
            self.save_jump(search.start.head());
        }
        self.end_replacement();
        self.close_letters();
    }

    /// Ends the search and returns to its start.
    pub(super) fn cancel_search(&mut self) {
        if let Some(search) = self.close_search() {
            self.reach(Some(&search.start), None);
            self.end_searching();
        }
    }

    /// Closes the prompt of a search, and saves its input for the next search.
    pub(super) fn close_search(&mut self) -> Option<Box<Search>> {
        let Some(Prompt { purpose: Purpose::Search(search), input, .. }) =
            self.prompt.take_if(|prompt| matches!(prompt.purpose, Purpose::Search(_)))
        else {
            return None;
        };
        let (is_regex, is_forward) = (search.is_regex, search.is_forward);
        if !input.is_empty() {
            self.last_search = Some(LastSearch { input, is_regex, is_forward });
        } else if let Some(last) = &mut self.last_search {
            last.is_forward = is_forward;
        }
        Some(search)
    }

    /// Saves a position in the file for `go-back`, if the cursor has moved away from it.
    pub(super) fn save_jump(&mut self, position: usize) {
        if !self.in_pane && self.file().cursor() != position {
            self.note_jump(position);
        }
    }

    /// Restores a position, and then moves the cursor to the head of `found`, which is a match or an
    /// empty selection. The view scrolls if they would not be visible. With an active mark, the
    /// selection is extended.
    pub(super) fn reach(&mut self, from: Option<&Position>, found: Option<Selection>) {
        let Some(Focused { document, view, marking, .. }) = self.searched() else { return };
        let old = view.first();
        if let Some(from) = from {
            from.restore(document, view);
        }
        if let Some(Selection { anchor: other_end, head }) = found {
            let anchor = if *marking { document.selections().primary().anchor } else { head };
            document.select(&Selections::new(vec![Selection { anchor, head }]));
            view.approach(document);
            // The cursor stays visible if the match is larger than the view.
            view.reveal(document.text(), other_end);
            view.reveal(document.text(), head);
        }
        if view.first() != old {
            self.tracker.glide();
        }
    }

    pub(super) fn ask_for_line(&mut self) {
        if self.searched().is_some() {
            self.ask("Go to line: ".into(), Purpose::Line { file: self.searched_file() });
        } else {
            self.message = SWITCH.into();
        }
    }

    /// Returns the ID of the file with the keyboard focus, or `None` for any other document.
    fn searched_file(&self) -> Option<FileId> {
        self.file().id().filter(|_| !self.in_pane)
    }

    /// Jumps to the line from the prompt, and saves the current position for `go-back`. The file of
    /// the prompt can have closed after a save.
    pub(super) fn go_to_line(&mut self, file: Option<FileId>, input: &str) {
        if file != self.searched_file() {
            self.message = "The line number was for another document".into();
            return;
        }
        let Some(place) = place(input) else {
            self.message = format!("Not a line number: {input}");
            return;
        };
        let Some(Focused { document, .. }) = self.searched() else { return };
        let old = document.selections().primary().head;
        let head = document.text().position(place);
        let covering = self.covering().filter(|_| self.in_documentation());
        let head = covering.map_or(head, |covering| covering.position_of(place));
        self.reach(None, Some(Selection::cursor(head)));
        if !self.in_pane {
            self.tracker.pulse();
        }
        self.save_jump(old);
    }
}

/// The answer to the repetition of a search before the first one.
pub(super) const NO_SEARCH: &str = "No earlier search";

pub(super) const SWITCH: &str = "Press C-x o to switch to the file first";

/// Reads a line such as `120`, or a line and a column such as `120:8`. Both count from 1.
fn place(input: &str) -> Option<Place> {
    let number = |digits: &str| {
        let is_number = !digits.is_empty() && digits.bytes().all(|digit| digit.is_ascii_digit());
        is_number.then(|| digits.parse().unwrap_or(usize::MAX).saturating_sub(1))
    };
    let (line, column) = input.trim().split_once(':').unwrap_or((input.trim(), "1"));
    Some(Place { line: number(line)?, column: number(column)? })
}
