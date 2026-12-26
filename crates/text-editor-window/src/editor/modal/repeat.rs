//! The repeat of the last change. It repeats the steps and the text that they left, and not the
//! keys, so that an accepted completion is a part of the text.

use std::ops::Range;

use text_editor_plugin::keys::{Moves, Operator, Step, TYPED_END};
use text_editor_text::{Area, Change, Edit, Selection, Selections, Side};

use super::AfterBlock;
use crate::editor::{Editor, Effect};

/// A part of a change.
#[derive(Clone, Debug)]
enum Part {
    Step {
        step: Step,
        count: Option<usize>,
        given: Option<char>,
        register: Option<char>,
    },
    /// Typed text, with the number of the characters that it removed on both sides of the cursor.
    Text {
        text: String,
        removed: [usize; 2],
    },
    /// The size of a selection in a mode, as the lines below the first one and the columns.
    Selection {
        mode: usize,
        lines: usize,
        columns: usize,
    },
}

/// The text that is typed at the cursor since the last movement.
#[derive(Clone, Debug)]
pub struct Typing {
    range: Range<usize>,
    removed: [usize; 2],
    /// The number of the insertions.
    times: usize,
    /// Whether the line has only the indentation that a command gave it.
    is_indented: bool,
    /// Whether the command that starts the text can still move the cursor.
    is_new: bool,
    /// The characters that each typed one replaced, with one text for each cursor.
    replaced: Vec<Vec<String>>,
    block: Option<AfterBlock>,
}

impl Typing {
    const fn new(cursor: usize) -> Self {
        Self {
            range: cursor..cursor,
            removed: [0; 2],
            times: 1,
            is_indented: false,
            is_new: false,
            replaced: Vec::new(),
            block: None,
        }
    }
}

#[derive(Debug, Default)]
pub struct Repeat {
    last: Vec<Part>,
    /// The parts of the current change.
    parts: Vec<Part>,
    /// The revision of the file before the current change.
    revision: Option<u64>,
    pub is_running: bool,
    /// The text that was typed last.
    pub typed: String,
}

impl Editor {
    /// Adds a step to the current change.
    pub(in crate::editor) fn note_step(&mut self, step: &Step, count: Option<usize>) {
        if self.repeat.is_running || self.prompt.is_some() {
            return;
        }
        let revision = self.file().revision;
        self.repeat.revision.get_or_insert(revision);
        let (given, register) = (self.modes.given, self.modes.register);
        self.repeat.parts.push(Part::Step { step: step.clone(), count, given, register });
    }

    /// Starts the current change with the size of the selection.
    pub(in crate::editor) fn note_selection(&mut self) {
        let (Some(mode), Some(ends)) = (self.mode(), self.modes.ends.list.last().copied()) else {
            return;
        };
        if self.repeat.is_running {
            return;
        }
        let text = self.document().text();
        let range = ends.range();
        let (first, last) = (text.place(range.start), text.place(range.end));
        let columns = match last.line - first.line {
            _ if self.modes.ends.is_open => usize::MAX,
            0 => last.column - first.column,
            _ if self.moves() == Moves::Block => last.column.abs_diff(first.column),
            _ => last.column,
        };
        self.repeat.parts = vec![Part::Selection { mode, lines: last.line - first.line, columns }];
        self.repeat.revision = Some(self.file().revision);
    }

    /// Makes the current change the last one, unless the mode still inserts text or an operator
    /// waits. A movement or a copy is no change, and a command is one if it changed the text.
    pub(in crate::editor) fn finish_change(&mut self) {
        let waits = self.modes.pending.is_some()
            || self.modes.searching.is_some()
            || self.putting.is_some();
        if self.repeat.is_running || self.typing.is_some() || waits {
            return;
        }
        let parts = std::mem::take(&mut self.repeat.parts);
        let revision = self.repeat.revision.take();
        let has_changed = revision.is_some_and(|revision| revision != self.file().revision);
        let changes = |part: &Part| {
            let Part::Step { step, .. } = part else { return false };
            matches!(step, Step::Operate(operator, ..) if *operator != Operator::Copy)
        };
        if has_changed || !self.modes.has_failed && parts.iter().any(changes) {
            self.repeat.last = parts;
        }
    }

    /// Drops the current change, for a command that is not repeated.
    pub(in crate::editor) fn forget_change(&mut self) {
        self.repeat.parts.clear();
        self.repeat.revision = None;
    }

    /// Repeats the last change at the cursor. A count takes the place of the old one, except for a
    /// change of a selection, which has its own size.
    pub(in crate::editor) fn repeat_change(&mut self, count: Option<usize>) -> Vec<Effect> {
        let mut parts = self.repeat.last.clone();
        let has_size = matches!(parts.first(), Some(Part::Selection { .. }));
        if let Some(count) = count.filter(|_| !has_size) {
            let counted = |part: &&mut Part| matches!(part, Part::Step { count: Some(_), .. });
            let has_count = parts.iter_mut().any(|part| counted(&part));
            // The count of a new line belongs to the typed text.
            let mut steps = parts.iter_mut().filter(|part| {
                let Part::Step { step, count, .. } = part else { return false };
                if has_count { count.is_some() } else { !matches!(step, Step::OpenLine { .. }) }
            });
            if let Some(Part::Step { count: old, .. }) = steps.next() {
                *old = Some(count);
            }
        }
        self.repeat.is_running = true;
        let mut effects = Vec::new();
        let (asked, place) = (self.asked(), self.modes.place);
        for part in &parts {
            match part {
                Part::Step { step, count, given, register } => {
                    (self.modes.count, self.modes.given) = (*count, *given);
                    self.modes.register = *register;
                    self.modes.has_failed = false;
                    effects.extend(self.run_step(step, &[]));
                    if self.asked() != asked {
                        (self.typing, self.modes.place) = (None, place);
                        break;
                    }
                    if self.modes.has_failed && step.is_needed() {
                        break;
                    }
                }
                Part::Text { text, removed } => {
                    self.place_typing();
                    let mut removed = *removed;
                    if self.replaces() {
                        removed[1] = text.chars().filter(|own| *own != '\n').count();
                    }
                    effects.extend(self.type_again(text, removed));
                    effects.extend(self.end_typing());
                }
                Part::Selection { mode, lines, columns } => {
                    self.select_again(*mode, *lines, *columns);
                }
            }
        }
        self.repeat.is_running = false;
        self.repeat.last = parts;
        effects
    }

    /// Replaces characters around each cursor with a string.
    fn type_again(&mut self, text: &str, [before, after]: [usize; 2]) -> Vec<Effect> {
        self.edit_document(|document| {
            let own = document.text();
            let edits = document.selections().iter().map(|selection| {
                let line = own.line_end(own.place(selection.head).line);
                let end = (selection.head + after).min(line.max(selection.head));
                Edit::new(selection.head.saturating_sub(before)..end, text)
            });
            let edits = edits.collect();
            let length = text.chars().count();
            document.edit(edits, |_, change| {
                let starts = change.edits().iter().map(|edit| edit.range.start);
                let heads = starts.map(|start| change.map(start, Side::Before) + length);
                Selections::new(heads.map(Selection::cursor).collect())
            })
        })
    }

    /// Starts to follow the text at the cursor.
    pub(in crate::editor) fn start_typing(&mut self) {
        if self.prompt.is_some() {
            return;
        }
        let times = self.modes.count.take().unwrap_or(1);
        let cursor = self.file().cursor();
        let is_indented = std::mem::take(&mut self.modes.is_indented);
        let block = self.modes.block.take();
        self.typing =
            Some(Typing { times, is_indented, is_new: true, block, ..Typing::new(cursor) });
    }

    /// Starts the typed text where the command left the cursor.
    pub(in crate::editor) fn place_typing(&mut self) {
        let cursor = self.file().cursor();
        if let Some(typing) = self.typing.as_mut().filter(|typing| typing.is_new) {
            typing.range = cursor..cursor;
            typing.is_new = false;
        }
    }

    /// Ends the typed text at the cursor, and inserts it as often as the count wanted.
    pub(in crate::editor) fn end_typing(&mut self) -> Vec<Effect> {
        let mut effects = self.trim_line();
        let Some(Typing { range, removed, times, block, .. }) = self.typing.take() else {
            return effects;
        };
        let text = self.document().text();
        let text = text.slice(range.start.min(text.len())..range.end.min(text.len()));
        if !text.is_empty() {
            self.repeat.typed.clone_from(&text);
        }
        let repeat = &self.repeat;
        let parts = if repeat.is_running { &repeat.last } else { &repeat.parts };
        let opens =
            parts.iter().any(|part| matches!(part, Part::Step { step: Step::OpenLine { .. }, .. }));
        if !self.repeat.is_running && !self.repeat.parts.is_empty() {
            self.repeat.parts.push(Part::Text { text: text.clone(), removed });
        }
        self.modes.changed = range.clone();
        if !self.repeat.is_running {
            self.name_position(TYPED_END, self.file().cursor());
        }
        if times > 1 {
            let own = self.document().text();
            let line = own.place(range.start).line;
            let indentation = own.slice(own.line_start(line)..own.first_letter(line));
            let again = if opens { format!("\n{indentation}{text}") } else { text };
            let room = if self.replaces() { removed[1].saturating_mul(times - 1) } else { 0 };
            let cursors = self.document().selections().iter().count();
            if self.has_room(again.len().saturating_mul(times - 1).saturating_mul(cursors)) {
                effects.extend(self.type_again(&again.repeat(times - 1), [0, room]));
            }
        }
        if let Some(after) = block {
            let document = &mut self.file_mut().document;
            let text = document.text();
            let first = document.selections().iter().map(|own| own.head).min().unwrap_or(0);
            let cursor = match after {
                _ if range.is_empty() => first,
                AfterBlock::First => first,
                AfterBlock::At(start) => {
                    text.next_character(start).min(text.line_end(text.place(start).line))
                }
            };
            document.select(&Selections::new(vec![Selection::cursor(cursor)]));
        }
        effects
    }

    /// Removes the indentation of a new line that is empty otherwise.
    fn trim_line(&mut self) -> Vec<Effect> {
        let Some(Typing { range, is_indented, .. }) = &self.typing else { return Vec::new() };
        let text = self.document().text();
        let line = text.line_start(text.place(range.end).line);
        let is_new = if range.is_empty() { *is_indented } else { range.start < line };
        let own = line..text.line_end(text.place(line).line);
        if !is_new || own.is_empty() || !text.slice(own.clone()).trim().is_empty() {
            return Vec::new();
        }
        self.edit_document(|document| document.delete_areas(&[Area::Characters(own)]))
    }

    /// Removes the character after each cursor in a mode that replaces text.
    pub(in crate::editor) fn make_room(&mut self) -> Vec<Effect> {
        if !self.replaces() {
            return Vec::new();
        }
        let mut replaced = Vec::new();
        let effects = self.edit_document(|document| {
            let text = document.text();
            let areas = document.selections().iter().map(|own| {
                let end = text.line_end(text.place(own.head).line);
                let range = own.head..text.next_character(own.head).min(end);
                replaced.push(text.slice(range.clone()));
                Area::Characters(range)
            });
            let areas: Vec<_> = areas.collect();
            document.delete_areas(&areas)
        });
        if let Some(typing) = &mut self.typing {
            typing.replaced.push(replaced);
        }
        effects
    }

    /// Restores the replaced characters in place of the last typed ones. Before the first typed
    /// one, the cursor only moves.
    pub(in crate::editor) fn restore_replaced(&mut self) -> Vec<Effect> {
        let old = self.typing.as_mut().and_then(|typing| typing.replaced.pop());
        let heads: Vec<_> = self.document().selections().iter().map(|own| own.head).collect();
        let text = self.document().text();
        let starts: Vec<_> = heads.iter().map(|head| text.previous_character(*head)).collect();
        let cursors = || Selections::new(starts.iter().copied().map(Selection::cursor).collect());
        let Some(old) = old.filter(|old| old.len() == heads.len()) else {
            self.file_mut().document.select(&cursors());
            return Vec::new();
        };
        let ranges = starts.iter().zip(&heads).map(|(start, head)| *start..*head);
        let edits = ranges.zip(&old).map(|(range, old)| Edit::new(range, old.as_str())).collect();
        let effects = self.edit_document(|document| {
            document.edit(edits, |_, change| {
                cursors().map(|own| Selection::cursor(change.map(own.head, Side::Before)))
            })
        });
        let cursor = self.file().cursor();
        if let Some(Typing { range, removed, .. }) = &mut self.typing {
            range.end = cursor;
            removed[1] = removed[1].saturating_sub(old.last().map_or(0, |old| old.chars().count()));
        }
        effects
    }

    /// Updates the range of the typed text after a change.
    pub(in crate::editor) fn follow_typing(&mut self, change: &Change) {
        let Some(Typing { range, removed, .. }) = &mut self.typing else { return };
        let (mut start, mut end) = (range.start, range.end);
        let mut shift = 0_isize;
        let mut own = 0_isize;
        for edit in change.edits() {
            let length = edit.text.chars().count().cast_signed();
            let gone = edit.range.len().cast_signed();
            if edit.range.end < range.start {
                shift += length - gone;
            } else if edit.range.start <= range.end {
                removed[0] += start.saturating_sub(edit.range.start);
                removed[1] += edit.range.end.saturating_sub(end);
                (start, end) = (start.min(edit.range.start), end.max(edit.range.end));
                own += length - gone;
            }
        }
        *range = start.saturating_add_signed(shift)..end.saturating_add_signed(shift + own);
    }

    /// Starts a new typed text if the cursor has left the old one.
    pub(in crate::editor) fn check_typing(&mut self) {
        if self.prompt.is_some() || self.in_pane {
            return;
        }
        let cursor = self.file().cursor();
        if self.typing.as_ref().is_some_and(|typing| typing.range.end != cursor) {
            self.typing = Some(Typing::new(cursor));
            let mode = self.mode();
            self.repeat.parts.clear();
            self.repeat.revision = Some(self.file().revision);
            if let Some(mode) = mode {
                let (given, register) = (None, None);
                self.repeat.parts.push(Part::Step {
                    step: Step::Mode(mode),
                    count: None,
                    given,
                    register,
                });
            }
            let document = &mut self.file_mut().document;
            document.hold_step(false);
            document.hold_step(true);
        }
    }
}
