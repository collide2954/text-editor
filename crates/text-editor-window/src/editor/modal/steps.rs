//! The steps of the keys in a mode: movements, operators and their targets.

use std::mem::{Discriminant, discriminant};
use std::ops::Range;

use text_editor_plugin::keys::{Edge, Goal, Moves, Operator, Scroll, Step, Target};
use text_editor_protocol::LONGEST_FILE;
use text_editor_text::{
    Area, Change, Document, Edit, Extent, Find, Movement, Object, Piece, Place, Reach, Selection,
    Selections, Shape, Side, Text, Use, joined,
};

use super::registers::{CLIPBOARD, Origin};
use super::{AfterBlock, Columns, Ends};
use crate::command::Command;
use crate::documentation::Documentation;
use crate::editor::marks::LAST_JUMP;
use crate::editor::prompts::Purpose;
use crate::editor::reading::Focused;
use crate::editor::{Editor, Effect, Prompt};
use crate::key::Key;
use crate::screen::View;

/// The open prompt, the number of the questions, and whether the terminal has the keyboard focus.
pub(in crate::editor) type Asked = (Option<Discriminant<Purpose>>, usize, bool);

/// The place of a piece that waits for the text of the clipboard, and the steps after it.
#[derive(Clone, Debug)]
pub struct Putting {
    is_after: bool,
    count: Option<usize>,
    rest: Vec<Step>,
}

impl Editor {
    /// Runs the steps of a key sequence. An operator without a target keeps the later steps.
    pub(in crate::editor) fn run_mode_steps(
        &mut self,
        steps: &[Step],
        keys: &[Key],
    ) -> Vec<Effect> {
        let mut effects = Vec::new();
        let leaves = |step: &Step| matches!(step, Step::Mode(_) | Step::Once(_));
        if self.typing.is_some() && steps.iter().any(leaves) {
            effects.extend(self.end_typing());
        }
        self.modes.has_failed = false;
        if self.moves().extends() {
            self.note_selection();
            if steps.iter().any(leaves) {
                self.keep_ends();
            }
        }
        self.hold_step();
        effects.extend(self.run_rest(steps, keys));
        effects
    }

    /// Returns what only the user answers. The steps of a key end when this changes, because they must
    /// not confirm a prompt that they have opened, or type into the terminal.
    pub(in crate::editor) fn asked(&self) -> Asked {
        let prompt = self.prompt.as_ref().map(|prompt| discriminant(&prompt.purpose));
        (prompt, self.asking.len(), self.in_pane && !self.in_documentation())
    }

    /// Runs steps until one of them has to wait or to ask the user, or until an operator finds no
    /// target or a register is empty.
    fn run_rest(&mut self, steps: &[Step], keys: &[Key]) -> Vec<Effect> {
        let mut effects = Vec::new();
        let asked = self.asked();
        for (place, step) in steps.iter().enumerate() {
            effects.extend(self.run_step(step, keys));
            let pending = self.modes.pending.as_mut().map(|pending| &mut pending.rest);
            let putting = self.putting.as_mut().map(|putting| &mut putting.rest);
            let searching = self.modes.searching.as_mut().map(|searching| &mut searching.rest);
            if let Some(rest) = pending.or(putting).or(searching) {
                // A search that belongs to an operator has the later steps of that one.
                if rest.is_empty() {
                    *rest = steps[place + 1..].to_vec();
                }
                return effects;
            }
            if self.modes.has_failed && step.is_needed() || self.asked() != asked {
                break;
            }
        }
        if !matches!(steps, [Step::Register | Step::Once(_)]) {
            self.end_command();
        }
        effects
    }

    /// Runs the steps after one that had to wait, unless it failed.
    pub(super) fn run_later(&mut self, mut effects: Vec<Effect>, rest: &[Step]) -> Vec<Effect> {
        if self.modes.has_failed {
            self.end_command();
        } else {
            effects.extend(self.run_rest(rest, &[]));
        }
        effects
    }

    /// Makes all changes until the end of the command one undo step.
    pub(super) fn hold_step(&mut self) {
        if self.prompt.is_none() && !self.in_pane {
            self.file_mut().document.hold_step(true);
        }
    }

    pub(super) fn end_command(&mut self) {
        self.drop_command();
        self.place_typing();
        self.end_once();
    }

    pub(in crate::editor) fn run_step(&mut self, step: &Step, keys: &[Key]) -> Vec<Effect> {
        if self.modes.pending.is_some() {
            match step {
                Step::Go(goal) => return self.finish_with(Target::Go(*goal)),
                Step::Select(target) => return self.finish_with(*target),
                _ => self.modes.pending = None,
            }
        }
        if self.wait_for_search(step) {
            return Vec::new();
        }
        let count = self.modes.count;
        match step {
            Step::Operate(..)
            | Step::Repeat
            | Step::Register
            | Step::Once(_)
            | Step::Press(_)
            | Step::Literal => {}
            Step::OpenLine { .. } => self.note_step(step, None),
            _ => self.note_step(step, count),
        }
        match step {
            Step::Command(name) => {
                let effects = match Command::find(name) {
                    Some(command) => self.run_counted(command),
                    None if self.prompt.is_none() => self.run_plugin_command(name),
                    None => Vec::new(),
                };
                self.modes.count = None;
                return effects;
            }
            Step::Go(goal) => {
                self.go(*goal);
                self.modes.count = None;
            }
            Step::Select(target) => {
                self.select_target(*target);
                self.modes.count = None;
            }
            Step::Operate(operator, Some(target), _) => {
                self.note_step(step, count);
                return self.operate_on(*operator, *target);
            }
            Step::Operate(operator, None, mode) => {
                if self.moves() == Moves::Cursor {
                    self.wait_for_target(*operator, *mode, keys);
                } else {
                    self.note_step(step, count);
                    return self.operate_on_selection(*operator);
                }
            }
            Step::Mode(mode) => self.enter_mode(*mode),
            Step::Once(mode) => {
                let old = self.spot().zip(self.mode()).map(|((spot, _), mode)| (spot, mode));
                self.enter_mode(*mode);
                self.modes.once = old;
            }
            Step::Press(name) => return self.press_in_view(name),
            Step::Literal => self.modes.is_literal = true,
            Step::Put { is_after } => {
                self.modes.count = None;
                return self.put(Putting { is_after: *is_after, count, rest: Vec::new() });
            }
            Step::SwapEnds { in_line } => self.swap_ends(*in_line),
            Step::ToLineEnds => {
                self.modes.ends.is_open = true;
                self.show_ends();
            }
            Step::Cursors { at_ends } => return self.place_cursors(*at_ends),
            Step::OpenLine { is_above } => return self.open_line(*is_above),
            Step::Register => self.modes.register = self.modes.given,
            Step::Repeat => return self.repeat_change(count),
            Step::Mark => {
                let cursor = self.heads().last().copied().filter(|_| self.prompt.is_none());
                if let Some((name, cursor)) = self.modes.given.zip(cursor) {
                    self.name_position(name, cursor);
                }
            }
            Step::Place(edge) => self.place_line(*edge),
            Step::SelectAgain => self.select_old(),
            Step::Record => {
                if let Some(name) = self.modes.given {
                    self.record(name);
                }
            }
            Step::Play { is_again } => {
                let name = self.modes.given.filter(|_| !is_again);
                if !self.play(name, count.unwrap_or(1)) {
                    self.fail();
                }
            }
        }
        Vec::new()
    }

    /// Runs the command that the listing or the view at the cursor has for a key.
    fn press_in_view(&mut self, name: &str) -> Vec<Effect> {
        let keys: Vec<Key> = name.parse().into_iter().collect();
        if self.prompt.is_none() {
            if let Some(command) = self.plugin_keys().and_then(|own| own.get(&keys)).cloned() {
                return self.run_plugin_command(&command);
            }
            let own = self.own_keys().and_then(|own| own.get(&keys)).copied();
            if let Some(command) = own.filter(|own| !own.needs_user()) {
                return self.run(command);
            }
        }
        self.message = format!("{name} is undefined here");
        Vec::new()
    }

    /// Runs an editor command as often as the count says, if it moves or changes something. Only the
    /// user confirms a prompt.
    fn run_counted(&mut self, command: Command) -> Vec<Effect> {
        if self.prompt.is_some() && command == Command::NewLine {
            return Vec::new();
        }
        let repeats = command.motion().is_some()
            || command.is_deletion()
            || matches!(command, Command::Undo | Command::Redo | Command::NextFault);
        let times = self.modes.count.filter(|_| repeats).unwrap_or(1);
        let mut effects = Vec::new();
        for _ in 0..times {
            if self.prompt.is_some() {
                effects.extend(self.run_in_line(command));
            } else {
                effects.extend(self.run(command));
            }
        }
        if matches!(command, Command::Undo | Command::Redo) {
            self.forget_change();
        }
        effects
    }

    /// Runs an action on the document with the keyboard focus, which is the input of an open prompt.
    pub(in crate::editor) fn with_document<T>(
        &mut self,
        act: impl FnOnce(&mut Document) -> T,
    ) -> T {
        if let Some(prompt) = &mut self.prompt {
            let mut document = prompt.document();
            let result = act(&mut document);
            prompt.take_document(&document);
            return result;
        }
        act(self.focused().document)
    }

    /// Changes the document with the keyboard focus.
    pub(in crate::editor) fn edit_document(
        &mut self,
        act: impl FnOnce(&mut Document) -> Change,
    ) -> Vec<Effect> {
        if self.prompt.is_none() && self.in_documentation() {
            self.refuse();
            return Vec::new();
        }
        let change = self.with_document(act);
        self.note_place(std::slice::from_ref(&change));
        if self.prompt.is_some() { Vec::new() } else { self.changed([change]) }
    }

    /// Stores the range of the text that one or more changes replaced.
    pub(in crate::editor) fn note_place(&mut self, changes: &[Change]) {
        let mut whole: Option<Range<usize>> = None;
        for change in changes {
            let [Some(first), Some(last)] = [change.edits().first(), change.edits().last()] else {
                continue;
            };
            let old = whole.unwrap_or(first.range.start..last.range.end);
            let start = change.map(old.start.min(first.range.start), Side::Before);
            whole = Some(start..change.map(old.end.max(last.range.end), Side::After));
        }
        self.modes.changed = whole.unwrap_or_else(|| self.modes.changed.clone());
    }

    fn fail(&mut self) {
        self.modes.has_failed = true;
    }

    /// Whether a file can have the text with this many bytes more. A count can repeat a long text.
    pub(in crate::editor) fn has_room(&mut self, added: usize) -> bool {
        let size = self.with_document(|document| document.text().byte(document.text().len()));
        self.macros.added = self.macros.added.saturating_add(added);
        let has_room = size.saturating_add(self.macros.added) <= LONGEST_FILE as usize;
        if !has_room {
            self.message = "The text would be too large for a file".into();
            self.fail();
        }
        has_room
    }

    /// Returns the positions that movements start from.
    pub(super) fn heads(&mut self) -> Vec<usize> {
        if self.moves().extends() {
            return self.modes.ends.list.iter().map(|ends| ends.head).collect();
        }
        self.with_document(|document| document.selections().iter().map(|own| own.head).collect())
    }

    /// Returns the target of each cursor, or `None` if one of them has none.
    fn reaches(&mut self, goal: Goal, used: Use) -> Option<Vec<(usize, Reach)>> {
        let (count, given) = (self.modes.count, self.modes.given);
        let heads = self.heads();
        let find = match goal {
            Goal::Find { is_forward, is_before } => {
                let find = Find { character: given?, is_forward, is_before, is_again: false };
                self.modes.find = Some(find);
                Some(find)
            }
            Goal::FindAgain { is_opposite } => {
                let find = self.modes.find?;
                Some(Find { is_forward: find.is_forward != is_opposite, is_again: true, ..find })
            }
            _ => None,
        };
        let named = match goal {
            Goal::Mark { name, is_line } => Some((self.named_place(name.or(given)?)?, is_line)),
            _ => None,
        };
        let found = match goal {
            Goal::Match { .. } | Goal::WordMatch { .. } => Some(self.found(goal)?),
            Goal::Search { .. } | Goal::Scroll { .. } => return None,
            _ => None,
        };
        let shown = match goal {
            Goal::Screen(_) => self.shown_lines()?,
            _ => 0..0,
        };
        let mut is_around = false;
        let columns = self.kept_columns(&heads, goal.is_by_rows());
        let view = self.view_of_rows();
        let (types, changed) = (self.types(), self.modes.changed.clone());
        let reaches = self.with_document(|document| {
            let text = document.text();
            let reach = |(place, &head): (usize, &usize)| {
                let reach = match (goal, find) {
                    _ if let Some(found) = &found => {
                        let (start, is_later) = found.next(head, count.unwrap_or(1))?;
                        is_around |= is_later;
                        position(text, start)
                    }
                    _ if let Some((at, is_line)) = named => {
                        let reach = position(text, at);
                        let line = Movement::LineHere.go(text, reach.head, None, used);
                        if is_line { line? } else { reach }
                    }
                    (Goal::Screen(edge), _) => {
                        let Range { start, end } = shown;
                        let more = count.unwrap_or(1) - 1;
                        let line = match edge {
                            Edge::Top => (start + more).min(end - 1),
                            Edge::Middle => usize::midpoint(start, end - 1),
                            Edge::Bottom => (end - 1).saturating_sub(more).max(start),
                        };
                        Reach { head: text.first_letter(line), extent: Extent::Lines }
                    }
                    (_, Some(find)) => Movement::Find(find).go(text, head, count, used)?,
                    (Goal::Text(movement), _) => movement.go(text, head, count, used)?,
                    (Goal::ChangeEnd, _) => {
                        let last = text.line_start(text.last_line());
                        let is_line = text.place(changed.end).line <= text.last_line();
                        position(text, if is_line { changed.end } else { last })
                    }
                    _ => {
                        let column = columns.get(place).copied().unwrap_or(0);
                        let lines = count.unwrap_or(1);
                        let last = if types { text.line_count() - 1 } else { text.last_line() };
                        if goal.is_by_rows() {
                            let by = (lines, goal == Goal::RowUp);
                            let head = view.rows_away(text, head, by, (last, column))?;
                            let line = text.place(head).line;
                            // An operator goes to the place where the cursor would be.
                            let used = if used == Use::Target { Use::Cursor } else { used };
                            position(text, head.min(text.last_place(line, used)))
                        } else {
                            vertical(text, head, (goal == Goal::Up, lines, last), column, used)?
                        }
                    }
                };
                Some((head, reach))
            };
            heads.iter().enumerate().map(reach).collect()
        });
        if let Some(found) = found.filter(|_| is_around) {
            self.tell_way(found.is_forward);
        }
        reaches
    }

    /// Returns the view with the rows of the document with the keyboard focus. The input of a prompt has
    /// one row.
    fn view_of_rows(&mut self) -> View {
        if self.prompt.is_some() { View::default() } else { self.focused().view.clone() }
    }

    /// Returns the column that each cursor keeps in movements up and down, or its cell in movements by
    /// rows.
    fn kept_columns(&mut self, heads: &[usize], is_by_rows: bool) -> Vec<usize> {
        let Columns { list, is_by_rows: was_by_rows } = &self.modes.columns;
        let is_same = is_by_rows == *was_by_rows
            // After a movement to the end of the line, both stay at the end.
            || list.iter().all(|(_, column)| *column == usize::MAX);
        if is_same && list.iter().map(|(head, _)| head).eq(heads) {
            return list.iter().map(|(_, column)| *column).collect();
        }
        let view = self.view_of_rows();
        self.with_document(|document| {
            let text = document.text();
            let column = |head: &usize| {
                if is_by_rows { view.cell_in_row(text, *head) } else { text.cluster(*head) }
            };
            heads.iter().map(column).collect()
        })
    }

    /// Returns the position in the file with a name. Some names belong to the last change, to the last
    /// selection and to the last jump.
    fn named_place(&mut self, name: char) -> Option<usize> {
        if self.prompt.is_some() || self.in_pane {
            return None;
        }
        let text = self.document().text();
        let changed = &self.modes.changed;
        let of = |name| self.file().names.get(&name).copied();
        match name {
            '[' | '.' => Some(changed.start),
            ']' => Some(text.previous_character(changed.end.min(text.len())).max(changed.start)),
            '<' => Some(of('<')?.min(of('>')?)),
            '>' => Some(of('<')?.max(of('>')?)),
            '`' | LAST_JUMP => Some(of(LAST_JUMP).unwrap_or(0)),
            _ => of(name),
        }
    }

    /// Shows the file with a named position, if it is another one. Returns whether it has done so.
    fn show_named(&mut self, goal: Goal) -> bool {
        if let (Goal::Mark { name: None, .. }, Some(name)) = (goal, self.modes.given)
            && let Some((index, position)) = self.named_position(name)
            && index != self.current
            && self.prompt.is_none()
        {
            self.note_jump(self.file().cursor());
            self.go_to(index, position);
            return true;
        }
        false
    }

    /// Scrolls so that the line of the cursor is at an edge or in the middle of the view.
    fn place_line(&mut self, edge: Edge) {
        let head = self.heads().last().copied().unwrap_or(0);
        if self.prompt.is_none() {
            let Focused { document, view, .. } = self.focused();
            view.place(document.text(), head, edge);
            self.tracker.glide();
        }
    }

    /// Returns the visible lines at the cursor.
    fn shown_lines(&mut self) -> Option<Range<usize>> {
        let has_view = self.prompt.is_none();
        let Focused { document, view, .. } = self.focused();
        view.follow(document);
        has_view.then(|| view.whole_lines(document.text()))
    }

    /// Scrolls for a movement, and returns the movement and the number of its lines or rows.
    fn scroll_for(&mut self, by: Scroll, is_down: bool) -> Option<(Goal, usize)> {
        let head = self.heads().last().copied()?;
        if self.prompt.is_some() {
            return None;
        }
        let count = self.modes.count;
        if by != Scroll::Lines {
            self.tracker.glide();
        }
        let Focused { document, view, .. } = self.focused();
        // A key can arrive before the view has followed the last one.
        view.follow(document);
        let text = document.text();
        let rows = view.scroll_with((by, is_down), count, head, text);
        let goal = match (view.wrap().is_some(), is_down) {
            (true, true) => Goal::RowDown,
            (true, false) => Goal::RowUp,
            (false, true) => Goal::Down,
            (false, false) => Goal::Up,
        };
        // The cursor of a scroll by lines moves with the text.
        (rows > 0).then_some((goal, rows))
    }

    /// Moves the cursors, or the ends of the selections.
    pub(super) fn go(&mut self, goal: Goal) {
        if let Goal::Scroll { by, is_down } = goal {
            let Some((goal, lines)) = self.scroll_for(by, is_down) else { return };
            self.modes.count = Some(lines);
            return self.go(goal);
        }
        let is_jump = goal.is_jump() && !self.show_named(goal) && self.prompt.is_none();
        let used = self.used();
        let heads = self.heads();
        let columns = match goal {
            Goal::Up | Goal::Down | Goal::RowUp | Goal::RowDown => {
                self.kept_columns(&heads, goal.is_by_rows())
            }
            Goal::Text(Movement::LineEnd) => vec![usize::MAX; heads.len()],
            _ => Vec::new(),
        };
        let Some(reaches) = self.reaches(goal, used) else { return self.fail() };
        if self.moves().extends() {
            for (ends, (_, reach)) in self.modes.ends.list.iter_mut().zip(&reaches) {
                ends.head = reach.head;
            }
            self.modes.ends.is_open = columns.first() == Some(&usize::MAX);
            self.show_ends();
        } else {
            self.set_cursors(reaches.iter().map(|(_, reach)| reach.head).collect());
        }
        self.modes.columns = Columns::default();
        if columns.len() == heads.len() && !columns.is_empty() {
            let list = self.heads().into_iter().zip(columns).collect();
            self.modes.columns = Columns { list, is_by_rows: goal.is_by_rows() };
        }
        if let Some(&old) = heads.last().filter(|_| is_jump) {
            self.save_jump(old);
        }
        self.follow_cursor();
    }

    fn follow_cursor(&mut self) {
        if self.prompt.is_none() {
            *self.focused().follows = true;
        }
    }

    /// Runs an operator between each cursor and its target.
    fn operate_on(&mut self, operator: Operator, target: Target) -> Vec<Effect> {
        let count = self.modes.count;
        let mut starts = Vec::new();
        let areas: Option<Vec<Area>> = match target {
            Target::Go(goal) => self.reaches(goal, Use::Target).map(|reaches| {
                let is_jump = goal.is_jump() && self.prompt.is_none() && !self.in_pane;
                if let Some((from, _)) = reaches.last().filter(|_| is_jump) {
                    self.note_jump(*from);
                }
                starts = reaches.iter().map(|(from, reach)| *from.min(&reach.head)).collect();
                self.with_document(|document| {
                    let text = document.text();
                    let areas = reaches.iter().map(|(from, reach)| {
                        let area = Area::between(text, *from, *reach);
                        if operator == Operator::Delete { area.widened(text) } else { area }
                    });
                    areas.collect()
                })
            }),
            Target::Lines => {
                starts = self.heads();
                self.with_document(|document| {
                    let text = document.text();
                    let areas: Option<Vec<_>> = starts
                        .iter()
                        .map(|head| {
                            let line = text.place(*head).line;
                            let last = line.saturating_add(count.unwrap_or(1) - 1);
                            (last <= text.last_line() || line < text.last_line())
                                .then(|| Area::lines(text, line, last))
                        })
                        .collect();
                    let is_case =
                        matches!(operator, Operator::Lower | Operator::Upper | Operator::SwapCase);
                    if is_case && count.unwrap_or(1) == 1 {
                        for head in &mut starts {
                            *head = text.first_letter(text.place(*head).line).min(*head);
                        }
                    }
                    areas
                })
            }
            Target::Object { object, is_around } => {
                let heads = self.heads();
                self.with_document(|document| {
                    let text = document.text();
                    let times = count.unwrap_or(1);
                    let area = |head: &usize| {
                        let area = object.at(text, *head, times, is_around)?;
                        Some(if operator == Operator::Delete { area.widened(text) } else { area })
                    };
                    heads.iter().map(area).collect()
                })
            }
        };
        // A replacement needs a character for each one of the count.
        let is_short = |text: &Text, area: &Area| area.range(text).len() < count.unwrap_or(1);
        let areas = areas.filter(|areas| {
            operator != Operator::Replace
                || !self.with_document(|document| {
                    areas.iter().any(|area| is_short(document.text(), area))
                })
        });
        let Some(areas) = areas else {
            self.fail();
            return Vec::new();
        };
        if starts.is_empty() {
            starts = self.with_document(|document| {
                areas.iter().map(|area| area.range(document.text()).start).collect()
            });
        }
        self.modes.count = None;
        self.operate(operator, &areas, &starts, 1)
    }

    /// Completes the waiting operator with a target, and then runs its later steps.
    pub(in crate::editor) fn finish_with(&mut self, target: Target) -> Vec<Effect> {
        let Some(pending) = self.modes.pending.take() else { return Vec::new() };
        let count = match (pending.count, self.modes.count) {
            (Some(one), Some(other)) => Some(one.saturating_mul(other)),
            (one, other) => one.or(other),
        };
        self.modes.count = count;
        let step = Step::Operate(pending.operator, Some(target), None);
        let effects = self.run_step(&step, &[]);
        if let Some(searching) = &mut self.modes.searching {
            searching.rest = pending.rest;
            return effects;
        }
        self.run_later(effects, &pending.rest)
    }

    pub(in crate::editor) fn finish_with_lines(&mut self) -> Vec<Effect> {
        self.modes.has_failed = false;
        self.hold_step();
        self.finish_with(Target::Lines)
    }

    fn operate_on_selection(&mut self, operator: Operator) -> Vec<Effect> {
        let (moves, ends) = (self.moves(), self.modes.ends.clone());
        let (areas, starts) = self.with_document(|document| {
            let (text, own) = (document.text(), document.selections());
            let areas = selected(text, own, moves);
            let starts = areas.iter().enumerate().map(|(place, area)| {
                let start = area.range(text).start;
                // An end that went to a line above keeps its column.
                let above = ends.list.get(place).filter(|ends| {
                    moves == Moves::Lines
                        && text.place(ends.head).line < text.place(ends.anchor).line
                });
                above.map_or(start, |ends| ends.head)
            });
            let starts = starts.collect::<Vec<_>>();
            (areas, starts)
        });
        let times = self.modes.count.take().unwrap_or(1);
        self.operate(operator, &areas, &starts, times)
    }

    /// Runs an operator on areas. `starts` are the positions of the cursors after a copy.
    fn operate(
        &mut self,
        operator: Operator,
        areas: &[Area],
        starts: &[usize],
        times: usize,
    ) -> Vec<Effect> {
        let given = self.modes.given.unwrap_or(' ');
        self.modes.changed = self.with_document(|document| {
            let ranges = || areas.iter().map(|area| area.range(document.text()));
            let start = ranges().map(|range| range.start).min().unwrap_or(0);
            start..ranges().map(|range| range.end).max().unwrap_or(0)
        });
        if operator != Operator::Copy && self.moves() == Moves::Cursor {
            // An undo goes back to here.
            self.set_cursors(starts.to_vec());
        }
        match operator {
            Operator::Copy => {
                let effects = self.keep(areas, Origin::Copied);
                self.set_cursors(starts.to_vec());
                effects
            }
            Operator::Delete => {
                let mut effects = self.keep(areas, Origin::Deleted);
                effects.extend(self.edit_document(|document| document.delete_areas(areas)));
                effects
            }
            Operator::Change => {
                self.modes.is_indented = matches!(areas, [Area::Lines(_)]);
                self.modes.block = match areas {
                    [Area::Block(_)] => Some(AfterBlock::First),
                    _ => None,
                };
                let mut effects = self.keep(areas, Origin::Deleted);
                effects.extend(self.edit_document(|document| change_areas(document, areas)));
                effects
            }
            Operator::Lower | Operator::Upper | Operator::SwapCase => {
                let effects = self.map(areas, |own| {
                    let swaps = operator == Operator::SwapCase;
                    let is_upper = if swaps {
                        !own.starts_with(char::is_uppercase)
                    } else {
                        operator == Operator::Upper
                    };
                    let new = if is_upper { own.to_uppercase() } else { own.to_lowercase() };
                    // A second swap would not change `SS` back to `ß`.
                    let is_lost = swaps && new.chars().count() != own.chars().count();
                    if is_lost { own.to_owned() } else { new }
                });
                self.set_cursors(starts.to_vec());
                effects
            }
            Operator::Replace => {
                // Without a selection, the cursor goes to the last one of the new characters.
                let is_target = self.moves() == Moves::Cursor;
                let after = |text: &Text, area: &Area| {
                    let Range { start, end } = area.range(text);
                    let count = text.cluster(end).saturating_sub(text.cluster(start));
                    if is_target { count.saturating_sub(1) } else { 0 }
                };
                let steps: Vec<_> = self.with_document(|document| {
                    areas.iter().map(|area| after(document.text(), area)).collect()
                });
                let effects = self.map(areas, |_| given.to_string());
                let cursors = self.with_document(|document| {
                    let (text, own) = (document.text(), document.selections());
                    let places = areas.iter().zip(own.iter()).zip(steps);
                    let places = places.map(|((area, own), steps)| match area {
                        Area::Lines(lines) => text.line_start(*lines.start()),
                        _ => own.head + steps,
                    });
                    places.collect()
                });
                self.set_cursors(cursors);
                effects
            }
            Operator::Join { keeps_space } => {
                self.set_cursors(starts.to_vec());
                let (lines, end) = self.with_document(|document| {
                    let text = document.text();
                    let own = areas.first().map(|area| area.first_and_last_line(text));
                    let (first, last) = own.unwrap_or_default();
                    (first..=last.max(first + 1), text.last_line())
                });
                if *lines.end() > end {
                    self.fail();
                    return Vec::new();
                }
                self.edit_document(|document| document.join_lines(&lines, keeps_space))
            }
            Operator::Indent | Operator::Outdent | Operator::Reindent | Operator::Comment => {
                self.shift_lines(operator, areas, times)
            }
        }
    }

    fn set_cursors(&mut self, positions: Vec<usize>) {
        let cursors = positions.into_iter().map(Selection::cursor).collect();
        self.with_document(|document| document.select(&Selections::new(cursors)));
    }

    fn map(&mut self, areas: &[Area], map: impl Fn(&str) -> String) -> Vec<Effect> {
        self.edit_document(|document| document.map_areas(areas, map))
    }

    /// Runs a command for whole lines on the lines of the areas, and moves the cursor to the text of
    /// the first one.
    fn shift_lines(&mut self, operator: Operator, areas: &[Area], times: usize) -> Vec<Effect> {
        if self.prompt.is_some() || self.in_documentation() {
            return Vec::new();
        }
        let text = self.document().text();
        let lines = areas.iter().map(|area| area.first_and_last_line(text));
        let lines: Vec<_> = lines.collect();
        let ranges = lines.iter().map(|(first, last)| Selection {
            anchor: text.line_start(*first),
            head: text.line_end(*last),
        });
        let ranges = Selections::new(ranges.collect());
        let is_empty = ranges.iter().all(Selection::is_empty);
        if operator == Operator::Indent {
            let count: usize = lines.iter().map(|(first, last)| last - first + 1).sum();
            let unit = self.file().indent_unit().len();
            if !self.has_room(unit.saturating_mul(times).saturating_mul(count)) {
                return Vec::new();
            }
        }
        self.file_mut().document.select(&ranges);
        let mut effects = Vec::new();
        if operator == Operator::Comment {
            effects.extend(self.toggle_comment());
        } else if !is_empty {
            let file = self.file_mut();
            let change = match operator {
                Operator::Indent => file.add_indent(times),
                Operator::Outdent => file.outdent(times),
                _ => file.reindent(),
            };
            effects.extend(self.changed([change]));
        }
        let document = &mut self.file_mut().document;
        let first = |(first, _): &(usize, usize)| {
            Selection::cursor(document.text().position(Place { line: *first, column: 0 }))
        };
        let cursors = Selections::new(lines.iter().map(first).collect());
        document.select(&cursors);
        self.go(Goal::Text(Movement::LineText));
        effects
    }

    /// Stores the text of the areas in the register of the command.
    fn keep(&mut self, areas: &[Area], origin: Origin) -> Vec<Effect> {
        if self.prompt.as_ref().is_some_and(Prompt::is_hidden) {
            return Vec::new();
        }
        let covering = self.covering().filter(|_| self.prompt.is_none() && self.in_documentation());
        let is_empty = self.prompt.is_none() && self.document().text().is_empty();
        if is_empty && origin == Origin::Deleted {
            return Vec::new();
        }
        let piece = match covering.map(Documentation::copy) {
            Some(pieces) => Piece::new(joined(&pieces)),
            None => self.with_document(|document| Piece::of(document.text(), areas)),
        };
        if piece.text.is_empty() {
            return Vec::new();
        }
        let is_shared = self.registers.keep(self.modes.register, &piece, origin);
        if is_shared { vec![Effect::Copy(piece.text)] } else { Vec::new() }
    }

    /// Inserts the register of the command. If another program can have changed the clipboard, the
    /// editor reads it first.
    fn put(&mut self, putting: Putting) -> Vec<Effect> {
        let name = self.modes.register.unwrap_or(CLIPBOARD);
        let is_shared = matches!(name, '"' | '+' | '*');
        if is_shared && !self.registers.is_current && !self.repeat.is_running {
            self.putting = Some(putting);
            return vec![Effect::Paste];
        }
        self.put_now(name, &putting)
    }

    fn put_now(&mut self, name: char, putting: &Putting) -> Vec<Effect> {
        let Some(mut piece) = self.registers.get(name).cloned() else {
            self.message = format!("The register {name} is empty");
            self.fail();
            return Vec::new();
        };
        let Putting { is_after, count, .. } = *putting;
        let times = count.unwrap_or(1);
        if self.prompt.is_some() {
            // A prompt has one line.
            piece = Piece::new(piece.text.lines().next().unwrap_or_default().to_owned());
        }
        if piece.shape == Shape::Block && self.moves() == Moves::Lines {
            piece = piece.into_lines();
        }
        // Only a piece of one line goes to each line of a block.
        let is_block = piece.shape == Shape::Block;
        let is_single = is_block || self.moves() == Moves::Block && piece.text.contains('\n');
        let (places, column) = self.with_document(|document| {
            let (text, own) = (document.text(), document.selections());
            let columns = own.iter().map(|own| text.place(own.head).column);
            (if is_single { 1 } else { own.iter().count() }, columns.max().unwrap_or(0))
        });
        if !self.has_room(piece.size(times, column).saturating_mul(places)) {
            return Vec::new();
        }
        if self.moves() == Moves::Cursor {
            if piece.text.is_empty() {
                return Vec::new();
            }
            return self.edit_document(|document| document.put(&piece, is_after, times));
        }
        let moves = self.moves();
        let areas =
            self.with_document(|document| selected(document.text(), document.selections(), moves));
        self.modes.register = None;
        let mut effects = if is_after { self.keep(&areas, Origin::Deleted) } else { Vec::new() };
        if piece.shape == Shape::Block {
            effects.extend(self.edit_document(|document| document.delete_areas(&areas)));
            effects.extend(self.edit_document(|document| document.put(&piece, false, times)));
            return effects;
        }
        effects.extend(
            self.edit_document(|document| document.replace_areas(&areas, &piece, is_after, times)),
        );
        effects
    }

    /// Continues with the text of the clipboard, or with the last known one. Returns `None` if no
    /// step waits for it.
    pub(in crate::editor) fn put_pasted(&mut self, text: Option<&str>) -> Option<Vec<Effect>> {
        let putting = self.putting.take()?;
        if let Some(text) = text {
            self.registers.note(text);
        }
        let effects = self.put_now(CLIPBOARD, &putting);
        Some(self.run_later(effects, &putting.rest))
    }

    /// Adds a line below or above that of each cursor, with the cursor in its indentation.
    pub(in crate::editor) fn open_line(&mut self, is_above: bool) -> Vec<Effect> {
        if self.prompt.is_some() || self.in_documentation() {
            return Vec::new();
        }
        self.modes.is_indented = true;
        if !is_above {
            let document = &mut self.file_mut().document;
            let text = document.text();
            let end = |own: Selection| Selection::cursor(text.line_end(text.place(own.head).line));
            let ends = document.selections().map(end);
            document.select(&ends);
            let change = self.file_mut().new_line();
            return self.changed([change]);
        }
        self.edit_document(|document| {
            let text = document.text();
            let edits = document.selections().iter().map(|own| {
                let start = text.line_start(text.place(own.head).line);
                let indentation = text.slice(start..text.first_letter(text.place(own.head).line));
                Edit::new(start..start, format!("{indentation}\n"))
            });
            document.edit(edits.collect(), |text, change| {
                let starts = change.edits().iter().map(|edit| {
                    let start = change.map(edit.range.start, Side::Before);
                    Selection::cursor(text.line_end(text.place(start).line))
                });
                Selections::new(starts.collect())
            })
        })
    }

    /// Selects a part of the text around each cursor, or extends the selections by it.
    fn select_target(&mut self, target: Target) {
        let Target::Object { object, is_around } = target else {
            if let Target::Go(goal) = target {
                self.go(goal);
            }
            return;
        };
        let times = self.modes.count.unwrap_or(1);
        let ends = self.modes.ends.clone();
        let extends = self.moves().extends();
        let found: Option<Vec<Area>> = self.with_document(|document| {
            let text = document.text();
            let area = |own: &Selection| {
                if own.is_empty() {
                    return object.at(text, own.head, times, is_around);
                }
                let range = own.range().start..text.next_character(own.range().end);
                object.beyond(text, &range, own.head < own.anchor, (times, is_around))
            };
            let is_nested = object.is_nested();
            let area =
                |own: &Selection| area(own).filter(|own| !is_nested || !own.range(text).is_empty());
            if extends {
                ends.list.iter().map(area).collect()
            } else {
                let cursors = document.selections().iter();
                cursors.map(|own| area(&Selection::cursor(own.head))).collect()
            }
        });
        let Some(areas) = found else { return self.fail() };
        // Words and brackets are parts of lines, and paragraphs are whole lines.
        let is_paragraph = object == Object::Paragraph;
        let wanted = match (self.moves(), areas.as_slice()) {
            (moves, _) if !moves.extends() => moves,
            (_, [Area::Lines(_), ..]) if is_paragraph => Moves::Lines,
            (moves, _) if is_paragraph => moves,
            (Moves::Lines, _) => Moves::Characters,
            (_, _) if object.is_nested() => Moves::Characters,
            (moves, _) => moves,
        };
        if let Some(mode) = self.mode_with(wanted).filter(|_| wanted != self.moves()) {
            self.enter_mode(mode);
        }
        let list = self.with_document(|document| {
            let text = document.text();
            let selection = |(place, area): (usize, &Area)| {
                let range = area.range(text);
                let own = ends.list.get(place).copied().unwrap_or_default();
                let (mut first, mut last) =
                    (range.start, text.previous_character(range.end).max(range.start));
                if let Area::Lines(lines) = area {
                    if is_paragraph {
                        first = text.cluster_start(*lines.start(), text.cluster(own.anchor));
                        last = text.line_start(*lines.end());
                    } else {
                        last = range.end;
                    }
                }
                let (anchor, head) =
                    if own.head < own.anchor { (last, first) } else { (first, last) };
                Selection { anchor, head }
            };
            areas.iter().enumerate().map(selection).collect()
        });
        self.modes.ends.list = list;
        self.modes.ends.is_open = false;
        self.show_ends();
    }

    /// Sets a cursor at one side of each selection. Lines that end before the end of a block get
    /// spaces, and those that end before its start get no cursor.
    fn place_cursors(&mut self, at_ends: bool) -> Vec<Effect> {
        let moves = self.moves();
        let to_line_ends = self.modes.ends.is_open;
        let areas =
            self.with_document(|document| selected(document.text(), document.selections(), moves));
        let [Area::Block(rows)] = areas.as_slice() else {
            let side = |range: Range<usize>| if at_ends { range.end } else { range.start };
            let places = self.with_document(|document| {
                areas.iter().map(|area| side(area.range(document.text()))).collect()
            });
            self.set_cursors(places);
            return Vec::new();
        };
        let ends = self.modes.ends.list.last().copied().unwrap_or_default();
        let (places, first) = self.with_document(|document| {
            let text = document.text();
            let (one, other) = (text.cluster(ends.anchor), text.cluster(ends.head));
            let column = if at_ends { one.max(other) + 1 } else { one.min(other) };
            let places = rows.iter().filter_map(|row| {
                let line = text.place(row.start).line;
                let end = text.line_end(line);
                let length = text.cluster(end);
                if at_ends && to_line_ends {
                    Some((end, 0))
                } else if length >= column {
                    Some((text.cluster_start(line, column), 0))
                } else {
                    at_ends.then(|| (end, column - length))
                }
            });
            (places.collect::<Vec<_>>(), rows.first().map_or(0, |row| row.start))
        });
        if !self.has_room(places.iter().map(|(_, spaces)| spaces).sum()) {
            return Vec::new();
        }
        self.modes.block = Some(AfterBlock::At(first));
        if places.iter().all(|(_, spaces)| *spaces == 0) {
            self.set_cursors(places.into_iter().map(|(place, _)| place).collect());
            return Vec::new();
        }
        self.edit_document(|document| {
            let edits = places.iter().map(|(at, spaces)| Edit::new(*at..*at, " ".repeat(*spaces)));
            document.edit(edits.collect(), |_, change| {
                let heads = places.iter().map(|(at, _)| change.map(*at, Side::After));
                Selections::new(heads.map(Selection::cursor).collect())
            })
        })
    }

    fn swap_ends(&mut self, in_line: bool) {
        let mut list = std::mem::take(&mut self.modes.ends.list);
        let is_block = in_line && self.moves() == Moves::Block;
        self.with_document(|document| {
            let text = document.text();
            for Selection { anchor, head } in &mut list {
                std::mem::swap(anchor, head);
                if is_block {
                    let line = |at| text.place(at).line;
                    (*anchor, *head) = (
                        text.cluster_start(line(*head), text.cluster(*anchor)),
                        text.cluster_start(line(*anchor), text.cluster(*head)),
                    );
                }
            }
        });
        self.modes.ends.list = list;
        self.show_ends();
    }

    /// Starts the ends of the selections at the cursors.
    pub(in crate::editor) fn start_ends(&mut self) {
        self.read_ends();
        self.modes.ends.is_open = false;
    }

    /// Reads the ends from the selections of the document.
    pub(in crate::editor) fn read_ends(&mut self) {
        let ends = self.with_document(|document| {
            let (text, own) = (document.text(), document.selections());
            let list = own.iter().map(|Selection { anchor, head }| {
                let inside = |end: usize, other: usize| {
                    if end > other { text.previous_character(end) } else { end }
                };
                Selection { anchor: inside(anchor, head), head: inside(head, anchor) }
            });
            Ends { list: list.collect(), shown: own.clone(), is_open: false }
        });
        self.modes.ends = ends;
    }

    /// Selects the text between the ends.
    pub(in crate::editor) fn show_ends(&mut self) {
        let (moves, ends) = (self.moves(), self.modes.ends.clone());
        let shown = self.with_document(|document| {
            let text = document.text();
            let selections = ends.list.iter().flat_map(|own| {
                let Range { start, end } = own.range();
                let line = |at| text.place(at).line;
                let ranges = match moves {
                    Moves::Block => {
                        Area::block(text, own.anchor, own.head, ends.is_open).ranges(text)
                    }
                    Moves::Lines => {
                        let (start, end) = (line(start), line(end) + 1);
                        Area::Characters(text.line_start(start)..text.line_start(end)).ranges(text)
                    }
                    _ => Area::Characters(start..text.next_character(end)).ranges(text),
                };
                let is_backward = own.head < own.anchor;
                ranges.into_iter().map(move |Range { start, end }| {
                    let (anchor, head) = if is_backward { (end, start) } else { (start, end) };
                    Selection { anchor, head }
                })
            });
            let cursors = ends.list.iter().map(|own| own.head).collect();
            document.select(&Selections::new(selections.collect()).with_cursors(cursors));
            document.selections().clone()
        });
        self.modes.ends.shown = shown;
        self.follow_cursor();
    }

    /// Ends the selections, with the cursors at their ends. A command that has already changed the
    /// selections keeps its cursors.
    pub(in crate::editor) fn leave_ends(&mut self) {
        let ends = std::mem::take(&mut self.modes.ends);
        self.with_document(|document| {
            if *document.selections() == ends.shown && !ends.list.is_empty() {
                let cursors = ends.list.iter().map(|own| Selection::cursor(own.head));
                document.select(&Selections::new(cursors.collect()));
            }
        });
    }

    /// Keeps the selection for a later one, as two named positions that move with the text.
    pub(in crate::editor) fn keep_ends(&mut self) {
        let (Some(mode), Some(ends)) = (self.mode(), self.modes.ends.list.last().copied()) else {
            return;
        };
        if self.moves().extends() && self.prompt.is_none() && !self.in_pane {
            self.modes.old = Some((mode, self.modes.ends.is_open));
            self.name_position('<', ends.anchor);
            self.name_position('>', ends.head);
        }
    }

    /// Selects the text of the last selection of the file.
    fn select_old(&mut self) {
        let of = |name| self.file().names.get(&name).copied();
        let ends = of('<').zip(of('>')).filter(|_| self.prompt.is_none() && !self.in_pane);
        let Some(((mode, is_open), (anchor, head))) = self.modes.old.zip(ends) else {
            return self.fail();
        };
        self.enter_mode(mode);
        self.modes.ends.list = vec![Selection { anchor, head }];
        self.modes.ends.is_open = is_open;
        self.show_ends();
    }

    /// Selects as much text as an earlier selection had.
    pub(in crate::editor) fn select_again(&mut self, mode: usize, lines: usize, columns: usize) {
        self.enter_mode(mode);
        let is_block = self.moves() == Moves::Block;
        let mut list = std::mem::take(&mut self.modes.ends.list);
        self.with_document(|document| {
            let text = document.text();
            for ends in &mut list {
                let line = text.place(ends.head).line + lines;
                let is_relative = lines == 0 || is_block;
                let first = if is_relative { text.cluster(ends.head) } else { 0 };
                ends.head = text.cluster_start(line, first.saturating_add(columns));
            }
        });
        self.modes.ends.list = list;
        self.modes.ends.is_open = columns == usize::MAX;
        self.show_ends();
    }
}

/// Returns the areas of the selections. A cursor stands for its character. The line break at the
/// end of the text is no part of an area.
fn selected(text: &Text, selections: &Selections, moves: Moves) -> Vec<Area> {
    let last = text.line_end(text.last_line());
    let range = |own: Selection| {
        let Range { start, end } = own.range();
        let end = if start == end { text.next_character(end) } else { end };
        start.min(last)..end.min(last)
    };
    match moves {
        Moves::Block => vec![Area::Block(selections.iter().map(Selection::range).collect())],
        Moves::Lines => {
            let lines = selections.iter().map(|own| {
                let Selection { anchor, head } = own;
                let (start, end) = (anchor.min(head), anchor.max(head));
                let first = text.place(start).line;
                let last = text.place(if end > start { end - 1 } else { end }).line;
                Area::lines(text, first, last)
            });
            lines.collect()
        }
        _ => selections.iter().map(|own| Area::Characters(range(own))).collect(),
    }
}

/// Deletes the content of the areas. Lines leave one line with the indentation of the first one.
fn change_areas(document: &mut Document, areas: &[Area]) -> Change {
    let text = document.text();
    let edits = areas.iter().flat_map(|area| match area {
        Area::Lines(lines) => {
            let first = text.first_letter(*lines.start());
            vec![Edit::new(first..text.line_end(*lines.end()).max(first), "")]
        }
        _ => area.ranges(text).into_iter().map(|range| Edit::new(range, "")).collect(),
    });
    let edits: Vec<_> = edits.collect();
    let column = |edit: &Edit| text.cluster(edit.range.start);
    let left = edits.iter().map(column).max().unwrap_or(0);
    // A line that ends before a block gets no cursor.
    let is_short = |edit: &Edit| matches!(areas, [Area::Block(_)]) && column(edit) < left;
    let own = edits.iter().filter(|edit| !is_short(edit));
    let starts: Vec<_> = own.map(|edit| edit.range.start).collect();
    document.edit(edits, |_, change| {
        let cursors = starts.iter().map(|start| change.map(*start, Side::Before));
        Selections::new(cursors.map(Selection::cursor).collect())
    })
}

/// Returns a position as the target of a movement.
fn position(text: &Text, head: usize) -> Reach {
    Reach { head: head.min(text.len()), extent: Extent::Before }
}

/// Returns the target of a movement by lines, which keeps a column.
fn vertical(
    text: &Text,
    head: usize,
    (is_up, lines, last): (bool, usize, usize),
    column: usize,
    used: Use,
) -> Option<Reach> {
    let line = text.place(head).line;
    let wanted = if is_up {
        (line > 0).then(|| line.saturating_sub(lines))?
    } else {
        (line < last).then(|| line.saturating_add(lines).min(last))?
    };
    let head = text.cluster_start(wanted, column).min(text.last_place(wanted, used));
    Some(Reach { head, extent: Extent::Lines })
}
