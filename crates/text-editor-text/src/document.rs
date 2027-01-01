use std::collections::BTreeSet;

use crate::history::History;
use crate::{
    Blocks, Change, ChangeError, Edit, Entry, Parts, Place, Selection, Selections, Shared, Side,
    Signs, Syntax, Text, comment, indent,
};

/// The entries of a document for its journal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Entries {
    /// The text of the first undo step and all entries after it, for the start of a journal.
    Whole(Text, Vec<Entry>),
    /// The entries since the last ones.
    More(Vec<Entry>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Motion {
    Left,
    Right,
    Up,
    Down,
    WordLeft,
    WordRight,
    LineStart,
    LineEnd,
    LinesUp(usize),
    LinesDown(usize),
    Start,
    End,
}

/// The changes that a document refuses. A change with one forbidden edit is refused as a whole.
/// Undo, redo and `load` always work.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Lock {
    #[default]
    Open,
    /// Refuses changes that add or remove a line break, and changes before the line `from`.
    Lines {
        from: usize,
    },
    /// Each change that starts before this position.
    Before(usize),
    /// Each change that is not inside one of these parts. The parts move with their text.
    Outside(Parts),
    All,
}

/// A text buffer with its selections and its undo tree.
#[derive(Clone, Debug, Default)]
pub struct Document {
    text: Text,
    selections: Selections,
    history: History,
    columns: Vec<usize>,
    lock: Lock,
    has_refused: bool,
    run: Run,
}

/// The last edit of a run of typed characters or of single deletions.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Run {
    is_deletion: bool,
    /// The last character that was typed or deleted.
    last: Option<char>,
}

impl Document {
    pub fn new(text: Text) -> Self {
        Self { text, ..Self::default() }
    }

    pub const fn text(&self) -> &Text {
        &self.text
    }

    pub const fn selections(&self) -> &Selections {
        &self.selections
    }

    pub fn select(&mut self, selections: &Selections) {
        self.selections = selections.within(self.text.len());
        self.columns.clear();
        self.history.end_step();
    }

    /// Exchanges the selections with those of another view of the document. The undo step continues, so
    /// the first ones have to return before the next change.
    pub fn swap_selections(&mut self, selections: &mut Selections) {
        *selections = selections.within(self.text.len());
        std::mem::swap(&mut self.selections, selections);
    }

    pub fn set_lock(&mut self, lock: Lock) {
        self.lock = lock;
    }

    /// Moves the lock with the text of a change.
    fn move_lock(&mut self, change: &Change) {
        if let Lock::Outside(parts) = &mut self.lock {
            parts.follow(change);
        }
    }

    /// Inserts text at each cursor, or replaces the selections with it. Consecutive calls share an
    /// undo step up to the start of the next word or line.
    pub fn insert(&mut self, text: &str) -> Change {
        self.continue_run(false, text.chars().next(), text.chars().next_back());
        self.columns.clear();
        self.replace(|_, selection| Edit::new(selection.range(), text))
    }

    /// Inserts a separate string at each cursor, as a separate undo step.
    pub fn insert_each(&mut self, pieces: &[String]) -> Change {
        self.columns.clear();
        self.end_step();
        let edits = self.selections.iter().zip(pieces);
        let edits = edits.map(|(own, piece)| Edit::new(own.range(), piece.as_str())).collect();
        let change = self.apply(edits);
        self.end_step();
        change
    }

    /// Applies a change that the user did not type, such as formatting. The selections move with
    /// their text. The change is added to the undo step `joins` if that is still the current step
    /// without later ones, and otherwise becomes a separate step.
    pub fn change(&mut self, change: &Change, joins: Option<usize>) -> Change {
        let selections = self.selections.moved(change);
        self.columns.clear();
        self.history.end_step();
        if let Some(step) = joins {
            self.history.resume_step(step);
        }
        let change = self.apply_with(change.clone(), selections);
        self.history.end_step();
        change
    }

    /// Applies edits as one change. `after` returns the selections in the new text.
    pub fn edit(
        &mut self,
        edits: Vec<Edit>,
        after: impl FnOnce(&Text, &Change) -> Selections,
    ) -> Change {
        self.columns.clear();
        self.end_step();
        let Ok(change) = Change::new(edits) else { return Change::default() };
        if self.refuses(&change) {
            self.has_refused = true;
            return Change::default();
        }
        let mut new = self.text.clone();
        if change.apply(&mut new).is_err() {
            return Change::default();
        }
        let after = after(&new, &change).within(new.len());
        self.apply_alone(change, after)
    }

    /// Keeps the undo step of the next change open for all later ones, until a call with `false`.
    pub const fn hold_step(&mut self, is_held: bool) {
        self.history.hold_step(is_held);
    }

    /// Replaces the text and clears the undo tree. `change` is the difference between the old and
    /// the new text, and moves the selections with their text. A cursor at an insertion point
    /// stays before the inserted text.
    pub fn load(&mut self, text: Text, change: &Change) {
        self.selections = self.selections.moved(change).within(text.len());
        self.text = text;
        self.columns.clear();
        self.history = History::default();
    }

    /// Replaces the text before the position `end`, and keeps the undo tree. No undo step may have
    /// changed that text. `change` is the difference between the old and the new text before `end`,
    /// and moves the selections there. The other selections stay at their text.
    pub fn replace_start(&mut self, end: usize, start: &str, change: &Change) {
        let rest = self.text.slice(end..self.text.len());
        let new_end = start.chars().count();
        self.text = Text::from((start.to_owned() + &rest).as_str());
        self.columns.clear();
        let moved = |selection: Selection| selection.after_start(end, new_end, change);
        self.selections = self.selections.map(moved);
        self.history.move_steps(end, new_end, moved);
    }

    /// Returns the number of the current undo step.
    pub const fn step(&self) -> usize {
        self.history.step()
    }

    /// Whether the document contains the changes of an undo step, which an undo removes.
    pub fn has_step(&self, step: usize) -> bool {
        self.history.has_step(step)
    }

    /// Ends the current undo step for good and returns its number, which then stands for exactly
    /// one text.
    pub fn seal_step(&mut self) -> usize {
        self.history.seal_step()
    }

    /// Sets the undo step whose text was saved, or `None` if no step has the saved text. The step
    /// must be sealed. A new document counts as saved.
    pub fn set_saved(&mut self, step: Option<usize>) {
        self.history.set_saved(step);
    }

    /// Returns the undo step whose text was saved.
    pub const fn saved(&self) -> Option<usize> {
        self.history.saved()
    }

    /// Whether the text is that of the saved undo step.
    pub fn is_saved(&self) -> bool {
        self.history.is_saved()
    }

    pub fn delete_backward(&mut self) -> Change {
        self.delete_character(Text::previous_character)
    }

    pub fn delete_forward(&mut self) -> Change {
        self.delete_character(Text::next_character)
    }

    pub fn delete_word_backward(&mut self) -> Change {
        self.delete_alone(Text::previous_word)
    }

    pub fn delete_word_forward(&mut self) -> Change {
        self.delete_alone(Text::next_word)
    }

    /// Returns the selected text of each cursor, or its line if nothing is selected.
    pub fn copy(&self) -> Vec<String> {
        self.covered(&self.cut_edits())
    }

    /// Cuts the same text as `copy` returns.
    pub fn cut(&mut self) -> (Vec<String>, Change) {
        self.take(self.cut_edits())
    }

    pub fn kill_line(&mut self) -> (Vec<String>, Change) {
        self.kill_to(|text, head| {
            let end = text.line_end(text.place(head).line);
            if end == head { (end + 1).min(text.len()) } else { end }
        })
    }

    /// Cuts from each cursor to the end that `end` returns for its position.
    pub fn kill_to(&mut self, end: impl Fn(&Text, usize) -> usize) -> (Vec<String>, Change) {
        let edits = self.selections.iter();
        let edits = edits.map(|own| Edit::new(own.head..end(&self.text, own.head), ""));
        self.take(without_overlap(edits.collect()))
    }

    /// Comments out the lines of the selections, or uncomments them. The selections then cover the
    /// same text and the added delimiters. `signs` has the delimiters of the language. A script or a
    /// style sheet in HTML has its own, and so do the children of a JSX element. The first line of the
    /// selections determines them. `blocks` and `syntax` are the same as in `new_line`.
    pub fn toggle_comment(
        &mut self,
        signs: Signs<'_>,
        blocks: Blocks<'_>,
        syntax: impl Fn(Place) -> Syntax,
    ) -> Change {
        let lines = comment::lines(&self.text, self.selections.iter());
        let first = lines.iter().find(|line| !self.text.is_blank(**line)).or(lines.first());
        let own = blocks.markup(&self.text, &syntax);
        let own = own.zip(first).and_then(|(markup, line)| markup.signs(*line, &syntax));
        let edits = comment::toggle(&self.text, &lines, own.unwrap_or(signs));
        let Ok(change) = Change::new(edits) else { return Change::default() };
        let after = self.selections.map(|selection| selection.around(&change));
        self.apply_alone(change, after)
    }

    /// Breaks the line at each cursor and indents the new line by the brackets of the code. A pair of
    /// brackets around the cursor gets an indented line between them. `unit` is the indentation
    /// unit. `syntax` returns the syntax at a place, where the end of a line stands for its line
    /// break.
    pub fn new_line(
        &mut self,
        unit: &str,
        blocks: Blocks<'_>,
        syntax: impl Fn(Place) -> Syntax,
    ) -> Change {
        let ranges = self.selections.iter().map(Selection::range);
        let markup = blocks.markup(&self.text, &syntax);
        let new_line =
            |range| indent::new_line(&self.text, &syntax, &range, unit, blocks, markup.as_ref());
        let edits = ranges.map(new_line);
        let edits = without_overlap(edits.collect());
        let Ok(change) = Change::new(edits) else { return Change::default() };
        let after = self.selections.map(|selection| {
            let end = selection.range().end;
            let edit = change.edits().iter().find(|edit| end <= edit.range.end);
            let head = edit.map_or(end, |edit| {
                let start = change.map(edit.range.start, Side::Before);
                start + indent::cursor_in_new_line(&edit.text)
            });
            Selection::cursor(head)
        });
        self.apply_alone(change, after)
    }

    /// Types a closing bracket, or the `>` of a tag. At the start of a line, the line moves to the
    /// indentation of the line with the matching opening bracket or tag. `blocks` and `syntax` are the
    /// same as in `new_line`.
    pub fn insert_closing(
        &mut self,
        bracket: char,
        blocks: Blocks<'_>,
        syntax: impl Fn(Place) -> Syntax,
    ) -> Change {
        let own = |text: &Text, position| match blocks {
            Blocks::Tags(tags) if bracket == '>' => {
                indent::before_tag_end(text, &syntax, position, tags)
            }
            _ => indent::before_closing(text, &syntax, position, bracket, blocks),
        };
        self.continue_run(false, Some(bracket), Some(bracket));
        self.columns.clear();
        let mut edits: Vec<Edit> = Vec::new();
        for range in self.selections.iter().map(Selection::range) {
            let line = self.text.line_start(self.text.place(range.start).line);
            if edits.last().is_none_or(|last| last.range.end < line) {
                edits.extend(own(&self.text, range.start));
            }
            edits.push(Edit::new(range, bracket));
        }
        self.apply(edits)
    }

    /// Indents each line of the selections by the lines above it, and moves a cursor in the
    /// indentation to its end. In a line that starts inside a comment or a string, this inserts one
    /// unit at the cursor. The parameters are the same as in `new_line`.
    pub fn indent(
        &mut self,
        unit: &str,
        blocks: Blocks<'_>,
        syntax: impl Fn(Place) -> Syntax,
    ) -> Change {
        let text = &self.text;
        let line = |selection: Selection| text.place(selection.head).line;
        let is_in_prose = |selection: Selection| {
            selection.is_empty() && indent::starts_in_prose(text, &syntax, line(selection))
        };
        let lines = self.lines_to_indent();
        let markup = blocks.markup(text, &syntax);
        let mut edits = indent::indent(text, &syntax, lines.into_iter(), unit, markup.as_ref());
        let in_prose = self.selections.iter().filter(|selection| is_in_prose(*selection));
        edits.extend(in_prose.map(|selection| Edit::new(selection.range(), unit)));
        let Ok(change) = Change::new(edits) else { return Change::default() };
        let after = self.selections.map(|selection| {
            if !selection.is_empty() || is_in_prose(selection) {
                return selection.around(&change);
            }
            let head = selection.head.max(text.first_letter(line(selection)));
            Selection::cursor(head).around(&change)
        });
        self.apply_alone(change, after)
    }

    /// Inserts one indentation unit at each cursor, or before each selected line.
    pub fn add_indent(&mut self, unit: &str) -> Change {
        if self.selections.iter().all(Selection::is_empty) {
            return self.insert(unit);
        }
        let starts = self.lines_to_indent().into_iter().map(|line| self.text.line_start(line));
        let edits = starts.map(|start| Edit::new(start..start, unit)).collect();
        let Ok(change) = Change::new(edits) else { return Change::default() };
        let after = self.selections.map(|selection| selection.around(&change));
        self.apply_alone(change, after)
    }

    /// Removes one indentation unit from the lines of the selections.
    pub fn remove_indent(&mut self, unit: &str) -> Change {
        let lines = comment::lines(&self.text, self.selections.iter()).into_iter();
        let edits = lines.map(|line| {
            let start = self.text.line_start(line);
            let indentation = self.text.slice(start..self.text.first_letter(line));
            Edit::new(start..start + indent::outdent(&indentation, unit), "")
        });
        let Ok(change) = Change::new(edits.collect()) else { return Change::default() };
        let after = self.selections.map(|selection| selection.around(&change));
        self.apply_alone(change, after)
    }

    /// Returns the lines of the selections without the selected blank lines. A blank line with a
    /// cursor is included.
    fn lines_to_indent(&self) -> BTreeSet<usize> {
        let line = |position| self.text.place(position).line;
        let cursors = self.selections.iter().filter(|selection| selection.is_empty());
        let cursors: BTreeSet<_> = cursors.map(|selection| line(selection.head)).collect();
        let mut lines = comment::lines(&self.text, self.selections.iter());
        lines.retain(|line| cursors.contains(line) || !self.text.is_blank(*line));
        lines
    }

    pub fn end_step(&mut self) {
        self.history.end_step();
    }

    pub fn undo(&mut self) -> Vec<Change> {
        let step = self.history.undo();
        self.replay(step)
    }

    pub fn redo(&mut self) -> Vec<Change> {
        let step = self.history.redo(None);
        self.replay(step)
    }

    pub fn redo_branch(&mut self, branch: usize) -> Vec<Change> {
        let step = self.history.redo(Some(branch));
        self.replay(step)
    }

    pub fn branches(&self) -> usize {
        self.history.branches()
    }

    /// Moves to any undo step, with undo and redo.
    pub fn go_to(&mut self, step: usize) -> Vec<Change> {
        let steps = self.history.go(step);
        self.replay(steps)
    }

    /// Moves to any undo step for a change that belongs to another document. The selections move with their
    /// text.
    pub fn follow_to(&mut self, step: usize) -> Vec<Change> {
        let selections = self.selections.clone();
        let changes = self.go_to(step);
        self.selections = changes.iter().fold(selections, |own, change| own.moved(change));
        changes
    }

    /// Notes that an undo step is a part of a change of more than one document.
    pub fn share_step(&mut self, step: usize, shared: Shared) {
        self.history.share(step, shared);
    }

    /// Returns the change of more than one document that an undo or a redo from `old` to the current step has
    /// undone or redone.
    pub fn shared_from(&self, old: usize) -> Option<&Shared> {
        self.history.shared_from(old)
    }

    /// Returns the undo steps before and after the part of a shared change in this document.
    pub fn steps_of(&self, change: u64) -> Option<([usize; 2], &Shared)> {
        self.history.steps_of(change)
    }

    /// Returns the next undo step on the way from the current one to another, or `None` at its end.
    pub fn step_towards(&self, step: usize) -> Option<usize> {
        self.history.step_towards(step)
    }

    /// Returns the text of an undo step.
    pub fn text_of(&self, step: usize) -> Text {
        let mut other = self.clone();
        other.go_to(step);
        other.text
    }

    /// Returns the entries for the journal since the last call. The first call after a change returns
    /// the whole undo tree.
    pub fn take_entries(&mut self) -> Option<Entries> {
        if let Some(entries) = self.history.take_entries() {
            return (!entries.is_empty()).then_some(Entries::More(entries));
        }
        if !self.history.has_steps() {
            return None;
        }
        let (text, entries) = self.history.whole(&self.text);
        self.history.keep_entries();
        Some(Entries::Whole(text, entries))
    }

    /// Records the entries from now on, because a journal already has the undo tree.
    pub fn keep_entries(&mut self) {
        self.history.keep_entries();
    }

    /// Returns the whole undo tree with the next [`Document::take_entries`] again.
    pub fn stop_entries(&mut self) {
        self.history.stop_entries();
    }

    /// Repeats an entry of a journal. After an error, the document is unchanged.
    pub fn repeat(&mut self, entry: Entry) -> Result<(), ChangeError> {
        match entry {
            Entry::Change { change, before, after } => {
                let inverse = change.apply(&mut self.text)?;
                self.selections = after.within(self.text.len());
                self.history.repeat(change, inverse, before, after);
            }
            Entry::Go { step } => {
                self.go_to(step);
            }
            Entry::Saved { step } => self.history.set_saved(step),
            Entry::Shared { step, shared } => self.history.share(step, shared),
        }
        Ok(())
    }

    /// Removes the oldest undo steps, so that a journal has the first text and at most about `most`
    /// bytes for the other steps.
    pub fn forget_old_steps(&mut self, most: usize) {
        self.history.forget_old(most);
    }

    pub fn move_to(&mut self, motion: Motion, extend: bool) {
        let (lines, up) = match motion {
            Motion::Up => (1, true),
            Motion::Down => (1, false),
            Motion::LinesUp(lines) => (lines, true),
            Motion::LinesDown(lines) => (lines, false),
            _ => {
                self.history.end_step();
                self.columns.clear();
                let text = &self.text;
                self.selections = self.selections.map(|selection| {
                    let head = target(text, selection, motion, extend);
                    Selection { anchor: if extend { selection.anchor } else { head }, head }
                });
                return;
            }
        };
        let column = |text: &Text, head| text.place(head).column;
        self.move_vertically(extend, column, |text, head, column| {
            vertical_target(text, head, lines, up, column)
        });
    }

    /// Moves the cursors up or down. Movements directly after each other keep the column of each cursor,
    /// which `column` returns for the first one. `target` returns the new position for a position and
    /// its column.
    pub fn move_vertically(
        &mut self,
        extend: bool,
        column: impl Fn(&Text, usize) -> usize,
        target: impl Fn(&Text, usize, usize) -> usize,
    ) {
        self.history.end_step();
        let text = &self.text;
        if self.columns.len() != self.selections.len() {
            self.columns = self.selections.iter().map(|own| column(text, own.head)).collect();
        }
        let mut columns = self.columns.iter().copied();
        self.selections = self.selections.map(|Selection { anchor, head }| {
            let head = target(text, head, columns.next().unwrap_or(0));
            Selection { anchor: if extend { anchor } else { head }, head }
        });
    }

    /// Ends the undo step before a typed or deleted character, unless the character continues the
    /// run. A run is one word with the whitespace after it, or a line break.
    fn continue_run(&mut self, is_deletion: bool, first: Option<char>, last: Option<char>) {
        let is_space = |character: Option<char>| character.is_some_and(char::is_whitespace);
        let old = std::mem::replace(&mut self.run, Run { is_deletion, last });
        let starts_word = is_space(old.last) && !is_space(first);
        if old.is_deletion != is_deletion || old.last == Some('\n') || starts_word {
            self.end_step();
        }
    }

    /// Deletes the selections, or else a character at each cursor. The deleted characters of
    /// consecutive calls share undo steps in the same way as typed ones.
    fn delete_character(&mut self, to: impl Fn(&Text, usize) -> usize) -> Change {
        if self.selections.iter().any(|selection| !selection.is_empty()) {
            return self.delete_alone(to);
        }
        let head = self.selections.primary().head;
        let range = Selection { anchor: head, head: to(&self.text, head) }.range();
        let character = self.text.slice(range).chars().next();
        self.continue_run(true, character, character);
        self.delete(to)
    }

    /// Deletes as a separate undo step.
    fn delete_alone(&mut self, to: impl Fn(&Text, usize) -> usize) -> Change {
        self.end_step();
        let change = self.delete(to);
        self.end_step();
        change
    }

    fn delete(&mut self, to: impl Fn(&Text, usize) -> usize) -> Change {
        self.columns.clear();
        self.replace(|text, selection| {
            let range = if selection.is_empty() {
                Selection { anchor: selection.head, head: to(text, selection.head) }.range()
            } else {
                selection.range()
            };
            Edit::new(range, "")
        })
    }

    /// Applies edits and returns the text that each one removes, or nothing if the change is refused.
    fn take(&mut self, edits: Vec<Edit>) -> (Vec<String>, Change) {
        self.end_step();
        let pieces = self.covered(&edits);
        let change = self.apply(edits);
        self.end_step();
        (if change.is_empty() { Vec::new() } else { pieces }, change)
    }

    fn covered(&self, edits: &[Edit]) -> Vec<String> {
        edits.iter().map(|edit| self.text.slice(edit.range.clone())).collect()
    }

    fn replace(&mut self, edit: impl Fn(&Text, Selection) -> Edit) -> Change {
        let edits = self.selections.iter().map(|selection| edit(&self.text, selection)).collect();
        self.apply(without_overlap(edits))
    }

    fn apply(&mut self, edits: Vec<Edit>) -> Change {
        let Ok(change) = Change::new(edits) else { return Change::default() };
        let after = self.selections.after(&change);
        self.apply_with(change, after)
    }

    fn apply_with(&mut self, change: Change, after: Selections) -> Change {
        if change.is_empty() {
            return Change::default();
        }
        if self.refuses(&change) {
            self.has_refused = true;
            return Change::default();
        }
        let Ok(inverse) = change.apply(&mut self.text) else { return Change::default() };
        self.move_lock(&change);
        let before = std::mem::replace(&mut self.selections, after);
        self.history.record(change.clone(), inverse, before, self.selections.clone());
        change
    }

    /// Applies a change as a separate undo step. The selections also move without a change.
    fn apply_alone(&mut self, change: Change, after: Selections) -> Change {
        self.columns.clear();
        self.end_step();
        if change.is_empty() {
            self.selections = after;
            return Change::default();
        }
        let change = self.apply_with(change, after);
        self.end_step();
        change
    }

    fn refuses(&self, change: &Change) -> bool {
        self.lock == Lock::All || !change.edits().iter().all(|edit| self.accepts(edit))
    }

    /// Whether the lock has refused a change since the last call.
    pub fn take_refusal(&mut self) -> bool {
        std::mem::take(&mut self.has_refused)
    }

    /// Whether the document accepts a change with this edit.
    pub fn accepts(&self, edit: &Edit) -> bool {
        let line = |position| self.text.place(position).line;
        match &self.lock {
            Lock::Open => true,
            Lock::Lines { from } => {
                let first = line(edit.range.start);
                !edit.text.contains('\n') && first == line(edit.range.end) && first >= *from
            }
            Lock::Before(end) => edit.range.start >= *end,
            Lock::Outside(parts) => parts.find(&edit.range).is_some(),
            Lock::All => false,
        }
    }

    fn cut_edits(&self) -> Vec<Edit> {
        let nothing_selected = self.selections.iter().all(Selection::is_empty);
        let edits = self.selections.iter().map(|selection| {
            if nothing_selected {
                let line = self.text.place(selection.head).line;
                let end = (self.text.line_end(line) + 1).min(self.text.len());
                Edit::new(self.text.line_start(line)..end, "")
            } else {
                Edit::new(selection.range(), "")
            }
        });
        without_overlap(edits.collect())
    }

    fn replay(&mut self, step: Option<(Vec<Change>, Selections)>) -> Vec<Change> {
        let Some((changes, selections)) = step else { return Vec::new() };
        for change in &changes {
            let _ = change.apply(&mut self.text);
            self.move_lock(change);
        }
        self.selections = selections;
        self.columns.clear();
        changes
    }
}

/// Joins the text that several cursors have cut or copied, with each piece on its own lines.
pub fn joined(pieces: &[String]) -> String {
    let mut text = String::with_capacity(pieces.iter().map(|piece| piece.len() + 1).sum());
    for piece in pieces.iter().filter(|piece| !piece.is_empty()) {
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(piece);
    }
    text
}

/// Merges overlapping edits. For example, a cursor after a selection can delete a word that starts
/// before the selection.
fn without_overlap(edits: Vec<Edit>) -> Vec<Edit> {
    let mut kept: Vec<Edit> = Vec::with_capacity(edits.len());
    for mut edit in edits {
        while let Some(last) = kept.pop_if(|last| edit.range.start < last.range.end) {
            let start = edit.range.start.min(last.range.start);
            edit = Edit::new(start..edit.range.end.max(last.range.end), last.text);
        }
        kept.push(edit);
    }
    kept
}

fn vertical_target(text: &Text, head: usize, lines: usize, up: bool, column: usize) -> usize {
    let line = text.place(head).line;
    if up && line == 0 {
        return 0;
    }
    if !up && line + 1 >= text.line_count() {
        return text.len();
    }
    let line = if up { line.saturating_sub(lines) } else { line.saturating_add(lines) };
    text.character_start(text.position(Place { line: line.min(text.line_count() - 1), column }))
}

fn target(text: &Text, selection: Selection, motion: Motion, extend: bool) -> usize {
    let head = selection.head;
    let line = text.place(head).line;
    let collapses = !extend && !selection.is_empty();
    match motion {
        Motion::Left if collapses => selection.range().start,
        Motion::Right if collapses => selection.range().end,
        Motion::Left => text.previous_character(head),
        Motion::Right => text.next_character(head),
        Motion::WordLeft => text.previous_word(head),
        Motion::WordRight => text.next_word(head),
        Motion::LineStart => {
            let letter = text.first_letter(line);
            if head == letter { text.line_start(line) } else { letter }
        }
        Motion::LineEnd => text.line_end(line),
        Motion::Start => 0,
        Motion::End => text.len(),
        Motion::Up | Motion::Down | Motion::LinesUp(_) | Motion::LinesDown(_) => head,
    }
}
