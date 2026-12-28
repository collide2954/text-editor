//! The modes of a key table. The table is data, and this module interprets it, so that a key runs at
//! once.

mod registers;
mod repeat;
mod seek;
mod steps;
mod table;

use std::mem::{Discriminant, discriminant};
use std::ops::Range;
use std::sync::Arc;

use text_editor_plugin::keys::{Cursor, Goal, Mode, Moves, Operator, Step};
use text_editor_text::{Find, Movement, Selection, Selections, Text, Use};

use table::{Match, ModeKeys, Table};

use super::prompts::Purpose;
use super::reading::{Cover, Focused};
use super::themes::Looks;
use super::{CANCEL, Editor, Effect, shown};
use crate::command::Command;
use crate::key::Key;
use crate::plugins::PluginJob;

pub(super) use registers::Registers;
pub(super) use repeat::{Repeat, Typing};
use seek::Searching;
pub(super) use steps::{Asked, Putting};
pub use table::KeyTable;

pub(super) type KeyTables = Looks<Arc<Table>>;

/// The largest count, which limits the time of a command.
const MOST: usize = 99_999;

/// The place that a mode belongs to. A file that is shown again starts with its first mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Spot {
    File(u64),
    View(u64),
    Input(u64),
    Pane(Cover),
    Prompt(Discriminant<Purpose>),
}

impl Spot {
    /// Returns the mode that this place has instead of another one.
    fn own(self, mode: usize, other: &Mode) -> usize {
        let own = match self {
            Self::Prompt(_) => other.prompt,
            Self::View(_) | Self::Pane(_) => other.view,
            Self::File(_) | Self::Input(_) => None,
        };
        own.unwrap_or(mode)
    }
}

/// An operator that waits for its target.
#[derive(Clone, Debug)]
pub(in crate::editor) struct Pending {
    pub operator: Operator,
    /// The mode for the keys of the target.
    mode: usize,
    /// The keys of the operator. Repeated, they stand for the line.
    keys: Vec<Key>,
    pub count: Option<usize>,
    /// The steps after the operator.
    pub rest: Vec<Step>,
}

/// The ends of the selections in a mode that extends them. Both are positions of characters inside
/// the selection.
#[derive(Clone, Debug, Default)]
pub(in crate::editor) struct Ends {
    pub list: Vec<Selection>,
    /// The selections in the document that show them.
    pub shown: Selections,
    /// Whether a block goes to the end of each line.
    pub is_open: bool,
}

/// The only cursor that stays after the same text was typed in the lines of a block.
#[derive(Clone, Copy, Debug)]
pub(in crate::editor) enum AfterBlock {
    First,
    At(usize),
}

/// The places in the line that movements up and down keep.
#[derive(Debug, Default)]
pub struct Columns {
    /// The position of each cursor with its column in the line, or with its cell in the row after a
    /// movement by rows.
    list: Vec<(usize, usize)>,
    is_by_rows: bool,
}

#[derive(Debug, Default)]
pub struct Modes {
    /// The mode of the file or of the pane.
    place: Option<(Spot, usize)>,
    prompt: Option<(Spot, usize)>,
    /// The mode that returns after one command, with its place.
    once: Option<(Spot, usize)>,
    /// Whether the next key has its usual meaning.
    pub(in crate::editor) is_literal: bool,
    pub(in crate::editor) count: Option<usize>,
    pub(in crate::editor) register: Option<char>,
    /// The typed character of the key sequence.
    pub(in crate::editor) given: Option<char>,
    pub(in crate::editor) pending: Option<Pending>,
    searching: Option<Searching>,
    pub(in crate::editor) ends: Ends,
    /// The mode of the last selection, and whether it went to the end of each line.
    pub(in crate::editor) old: Option<(usize, bool)>,
    pub(in crate::editor) find: Option<Find>,
    pub(in crate::editor) columns: Columns,
    /// The range of the text that a command changed last.
    pub(in crate::editor) changed: Range<usize>,
    /// Whether the last command left the cursor on a line with only its indentation.
    pub(in crate::editor) is_indented: bool,
    /// The end of the typing in the lines of a block, if the last command started it.
    pub(in crate::editor) block: Option<AfterBlock>,
    /// Whether the last command had no target.
    pub(in crate::editor) has_failed: bool,
}

impl Modes {
    /// Whether a mode returns after the next complete command.
    pub(in crate::editor) const fn is_once(&self) -> bool {
        self.once.is_some()
    }
}

impl Editor {
    /// Sets the key table, or the usual keys.
    pub fn set_key_table(&mut self, table: Option<KeyTable>) {
        self.key_tables.set(table);
        self.restart_modes();
    }

    /// Drops the state of the modes, because the key table is a different one.
    fn restart_modes(&mut self) {
        self.modes = Modes::default();
        self.typing = None;
        self.pending.clear();
        for file in &mut self.files {
            file.document.hold_step(false);
        }
        self.settle_mode();
        self.renew_plugin_list();
    }

    /// Replaces the list of the installed key tables. The table in use can have a new version, or
    /// its plugin can be gone, and then the usual keys return.
    pub(in crate::editor) fn receive_key_tables(&mut self, tables: Vec<KeyTable>) {
        let old = self.table().cloned();
        self.key_tables.receive(tables);
        if self.table() != old.as_ref() {
            self.restart_modes();
        }
    }

    /// Uses the key table that was selected in the prompt, also after the next start.
    pub(in crate::editor) fn keep_keys(&mut self, id: Option<String>) -> Vec<Effect> {
        self.key_tables.keep(id.as_deref());
        self.restart_modes();
        vec![Effect::Plugins(PluginJob::KeepKeys(id))]
    }

    fn table(&self) -> Option<&Arc<Table>> {
        self.key_tables.own.as_ref().map(|own| &own.file)
    }

    /// Returns the place with the keyboard focus and its first mode. The terminal, a search,
    /// `replace`, `go-to-letters` and a question do not have modes.
    fn spot(&self) -> Option<(Spot, usize)> {
        let start = self.table()?.start;
        if let Some(prompt) = &self.prompt {
            let has_modes = !prompt.is_question()
                && !self.is_searching()
                && !self.is_replacing()
                && !self.asks_for_letters();
            return has_modes.then(|| (Spot::Prompt(discriminant(&prompt.purpose)), start.prompt));
        }
        if self.in_pane {
            return self.covering().and(self.cover).map(|cover| (Spot::Pane(cover), start.view));
        }
        let file = self.file();
        Some(match (&file.listing, &file.plugin_view) {
            (Some(listing), _) if !listing.is_typed() => (Spot::View(file.shown), start.view),
            (_, Some(view)) if view.has_input() => (Spot::Input(file.shown), start.input),
            (_, Some(_)) => (Spot::View(file.shown), start.view),
            _ if file.git.is_some() && file.is_listing() => (Spot::View(file.shown), start.view),
            _ => (Spot::File(file.shown), start.file),
        })
    }

    /// Returns the current mode. A selection that a command or the mouse made has its own mode.
    pub(in crate::editor) fn mode(&self) -> Option<usize> {
        let table = self.table()?;
        if let Some(pending) = &self.modes.pending {
            return Some(pending.mode);
        }
        let (spot, first) = self.spot()?;
        let kept = [self.modes.place, self.modes.prompt].into_iter().flatten();
        let mode = kept.into_iter().find(|(own, _)| *own == spot).map_or(first, |(_, mode)| mode);
        let own = &table.mode(mode).mode;
        if self.prompt.is_some() || own.types {
            return Some(mode);
        }
        let selections = self.focused_selections();
        let has_text = !selections.iter().all(Selection::is_empty);
        Some(match own.moves.extends() {
            true if !has_text && *selections != self.modes.ends.shown => first,
            false if has_text => table.start.selection,
            _ => mode,
        })
    }

    pub(in crate::editor) fn moves(&self) -> Moves {
        let table = self.table();
        self.mode().zip(table).map_or_default(|(mode, table)| table.mode(mode).mode.moves)
    }

    /// Returns the first mode whose movements have this effect.
    pub(in crate::editor) fn mode_with(&self, moves: Moves) -> Option<usize> {
        self.table()?.with_moves(moves)
    }

    /// Whether typed characters are inserted, which is always so without a key table.
    pub(in crate::editor) fn types(&self) -> bool {
        let table = self.table();
        self.mode().zip(table).is_none_or(|(mode, table)| table.mode(mode).mode.types)
    }

    pub(in crate::editor) fn replaces(&self) -> bool {
        let table = self.table();
        self.mode().zip(table).is_some_and(|(mode, table)| table.mode(mode).mode.replaces)
    }

    /// Returns the use of a movement in the current mode.
    pub(in crate::editor) fn used(&self) -> Use {
        if self.types() || self.moves().extends() { Use::Selection } else { Use::Cursor }
    }

    /// Returns the text of the mode for the mode line, and the shape of its cursor.
    pub(in crate::editor) fn shown_mode(&self) -> (Option<String>, Cursor) {
        let table = self.table();
        let Some((mode, table)) = self.mode().zip(table) else { return (None, Cursor::Bar) };
        let mode = &table.mode(mode).mode;
        (Some(mode.tag.clone()), mode.cursor)
    }

    /// Changes the mode of the place with the keyboard focus. A prompt and a view can have a mode of
    /// their own in its place.
    pub(in crate::editor) fn enter_mode(&mut self, mode: usize) {
        let Some((spot, _)) = self.spot() else { return };
        let Some(table) = self.table().cloned() else { return };
        let mode = spot.own(mode, &table.mode(mode).mode);
        let (old, own) = (self.moves(), &table.mode(mode).mode);
        if own.moves.extends() && !old.extends() {
            self.start_ends();
        } else if old.extends() && !own.moves.extends() {
            self.leave_ends();
        }
        let place = Some((spot, mode));
        if self.prompt.is_some() {
            self.modes.prompt = place;
        } else {
            self.modes.place = place;
        }
        if own.moves.extends() {
            self.show_ends();
        }
        if own.types {
            self.start_typing();
        }
    }

    /// Returns to the mode before the one command in another mode. A selection is not complete yet. A
    /// prompt or a pane that the command has opened keeps the keyboard focus.
    pub(in crate::editor) fn end_once(&mut self) {
        let Some((spot, mode)) = self.modes.once else { return };
        let is_there = |editor: &Self| editor.spot().is_some_and(|(own, _)| own == spot);
        let left =
            (!is_there(self)).then(|| (self.prompt.take(), std::mem::take(&mut self.in_pane)));
        if !self.moves().extends() {
            self.modes.once = None;
            if is_there(self) {
                self.note_step(&Step::Mode(mode), None);
                self.enter_mode(mode);
            }
        }
        if let Some(left) = left {
            (self.prompt, self.in_pane) = left;
        }
    }

    /// Returns the keys of the current mode, unless the next key has its usual meaning.
    pub(in crate::editor) fn mode_keys(&self) -> Option<&ModeKeys> {
        let table = self.table().filter(|_| !self.modes.is_literal)?;
        Some(table.mode(self.mode()?))
    }

    /// Returns the keys that run the command of a listing or a view for this key.
    pub(in crate::editor) fn keys_in_view(&self, key: &str) -> String {
        let keys = self.table().zip(key.parse().ok());
        let keys = keys.and_then(|(table, own)| table.mode(table.start.view).instead_of(own));
        keys.map_or_else(|| key.to_owned(), |keys| shown(&keys))
    }

    /// Returns the command with a short name in the key table.
    pub(in crate::editor) fn short_name(&self, name: &str) -> Option<Command> {
        self.table()?.names.get(name).copied()
    }

    /// Runs what `M-x` accepts only with a key table: a line number, or the short name of
    /// `open-file` with a path.
    pub(in crate::editor) fn run_short(&mut self, input: &str) -> Option<Vec<Effect>> {
        self.table().filter(|table| !table.names.is_empty())?;
        if let Some((name, path)) = input.trim().split_once(' ')
            && self.short_name(name) == Some(Command::OpenFile)
        {
            return Some(self.open_typed(path.trim()));
        }
        self.modes.count = Some(input.trim().parse().ok()?);
        self.go(Goal::Text(Movement::TextEnd));
        self.modes.count = None;
        Some(Vec::new())
    }

    /// Returns the keys of the operator that waits for its target.
    pub(in crate::editor) fn operator_keys(&self) -> Option<&[Key]> {
        self.modes.pending.as_ref().map(|pending| pending.keys.as_slice())
    }

    /// Whether the pressed keys are the start of a longer sequence.
    pub(in crate::editor) fn is_waiting(&self) -> bool {
        !self.pending.is_empty() || self.operator_keys().is_some()
    }

    /// Whether a command is incomplete or waits for the clipboard.
    pub(in crate::editor) fn is_in_command(&self) -> bool {
        let has_start = self.modes.count.is_some() || self.modes.register.is_some();
        let waits = self.putting.is_some() || self.modes.searching.is_some();
        has_start || self.is_waiting() || waits
    }

    /// Runs the key sequence in the current mode. The keys of a listing or a view take precedence
    /// over some of the keys, so this is called before and after them. Returns `None` if the mode
    /// does not have the sequence.
    pub(in crate::editor) fn press_in_mode(&mut self, is_first: bool) -> Option<Vec<Effect>> {
        let table = self.table().cloned()?;
        let mode = table.mode(self.mode()?);
        if self.modes.is_literal {
            return None;
        }
        if is_first {
            let digit = match self.pending.as_slice() {
                [key] if mode.mode.counts => key.typed().and_then(|typed| typed.to_digit(10)),
                _ => None,
            };
            if let Some(digit) = digit.filter(|digit| *digit > 0 || self.modes.count.is_some()) {
                let count = self.modes.count.unwrap_or(0) * 10 + digit as usize;
                self.modes.count = Some(count.min(MOST));
                self.pending.clear();
                return Some(Vec::new());
            }
            let is_repeated = self.modes.pending.as_ref().is_some_and(|pending| {
                pending.keys == self.pending
                    || self.pending.len() == 1 && pending.keys.last() == self.pending.last()
            });
            if is_repeated {
                self.pending.clear();
                return Some(self.finish_with_lines());
            }
        }
        if self.macros.is_recording() && mode.leads_to(&self.pending, &Step::Record) {
            let keys = std::mem::take(&mut self.pending);
            self.stop_recording(keys.len());
            return Some(Vec::new());
        }
        match mode.find(&self.pending, is_first) {
            Match::Steps(steps, _) if is_first && self.is_for_git_status(&steps) => None,
            Match::Steps(steps, given) => {
                let keys = std::mem::take(&mut self.pending);
                self.modes.given = given;
                Some(self.run_mode_steps(&steps, &keys))
            }
            Match::Start => Some(Vec::new()),
            Match::Nothing => None,
        }
    }

    /// Whether the pressed keys are those of `*git*`, whose commands work on the selected lines. The
    /// steps of the mode for these keys edit the text, which is not possible there.
    fn is_for_git_status(&self, steps: &[Step]) -> bool {
        let own = self.own_keys().filter(|_| self.in_git_status());
        steps.iter().any(Step::edits)
            && own.is_some_and(|own| own.keys().any(|keys| keys.starts_with(&self.pending)))
    }

    /// Ends the selection of a mode or of the mark. The cursor stays at its end.
    pub(in crate::editor) fn end_selection(&mut self) {
        if let Some((_, first)) = self.spot().filter(|_| self.moves().extends()) {
            self.enter_mode(first);
        }
        let Focused { document, marking, .. } = self.focused();
        *marking = false;
        let cursor = Selection::cursor(document.selections().cursor());
        document.select(&Selections::new(vec![cursor]));
    }

    /// Lets an operator wait for its target.
    pub(in crate::editor) fn wait_for_target(
        &mut self,
        operator: Operator,
        mode: Option<usize>,
        keys: &[Key],
    ) {
        let Some(table) = self.table() else { return };
        self.modes.pending = Some(Pending {
            operator,
            mode: mode.unwrap_or(table.start.target),
            keys: keys.to_vec(),
            count: self.modes.count.take(),
            rest: Vec::new(),
        });
    }

    /// Drops the count, the register and the operator of an incomplete command.
    pub(in crate::editor) fn drop_command(&mut self) {
        (self.modes.count, self.modes.register, self.modes.pending) = (None, None, None);
        self.modes.given = None;
    }

    /// Returns every place to its first mode, whatever the table says about the key. An incomplete
    /// key sequence ends first.
    pub(in crate::editor) fn cancel_modes(&mut self, key: Key) -> Vec<Effect> {
        if key != CANCEL || self.table().is_none() {
            return Vec::new();
        }
        let was_waiting = self.is_waiting();
        self.drop_command();
        if was_waiting {
            return Vec::new();
        }
        let effects = self.end_typing();
        self.modes.is_literal = false;
        self.modes.once = None;
        if self.prompt.is_none() {
            self.keep_ends();
            self.leave_ends();
            self.modes.place = None;
        }
        effects
    }

    /// Adjusts the cursors and the selections to the mode after a key, a click or an event.
    pub(in crate::editor) fn settle_mode(&mut self) {
        if self.prompt.is_none() {
            self.modes.prompt = None;
            self.end_searching();
        }
        let Some((mode, (spot, _))) = self.mode().zip(self.spot()) else { return };
        let is_waiting = self.modes.pending.is_some();
        if !is_waiting && !matches!(spot, Spot::Prompt(_)) {
            if self.modes.place.is_none_or(|(own, _)| own != spot) {
                self.typing = None;
            }
            self.modes.place = Some((spot, mode));
        }
        let types = self.types();
        for (index, file) in self.files.iter_mut().enumerate() {
            file.document.hold_step(index == self.current && types && self.typing.is_some());
        }
        if is_waiting {
            return;
        }
        if self.moves().extends() {
            if *self.focused_selections() != self.modes.ends.shown {
                self.read_ends();
            }
        } else if !types && self.moves() == Moves::Cursor && self.modes.once.is_none() {
            self.rest_on_characters();
        }
        self.check_typing();
        self.finish_change();
    }

    /// Moves cursors from the end of a line to its last character.
    fn rest_on_characters(&mut self) {
        let rest = |text: &Text, selections: &Selections| {
            selections.map(|selection| {
                let line = text.place(selection.head).line.min(text.last_line());
                let head = selection.head.min(text.last_place(line, Use::Cursor));
                if selection.is_empty() { Selection::cursor(head) } else { selection }
            })
        };
        self.with_document(|document| {
            let rested = rest(document.text(), document.selections());
            if rested != *document.selections() {
                document.select(&rested);
            }
        });
    }

    /// Whether typed characters are commands in the current mode.
    pub(in crate::editor) fn is_command_mode(&self) -> bool {
        !self.types() && !self.modes.is_literal
    }

    /// Moves the cursor to the changed text after an undo or a redo, in a mode that does not insert
    /// text. It keeps the old position in the first changed line or in the one above.
    pub(in crate::editor) fn leave_old_selection(&mut self, is_undo: bool) {
        if !self.types() {
            let start = self.modes.changed.start;
            let document = &mut self.file_mut().document;
            let text = document.text();
            let old = document.selections().primary().range().start;
            let first = text.place(start).line;
            let is_near = [first, first.saturating_sub(1)].contains(&text.place(old).line);
            let cursor = match () {
                () if !is_undo => start.max(text.first_letter(first)),
                () if is_near => old,
                () => text.first_letter(first),
            };
            document.select(&Selections::new(vec![Selection::cursor(cursor)]));
        }
    }

    /// Returns the selections of the document with the keyboard focus.
    pub(in crate::editor) fn focused_selections(&self) -> &Selections {
        let covering = self.covering().filter(|_| self.in_documentation());
        covering.map_or_else(|| self.document(), |covering| &covering.document).selections()
    }
}
