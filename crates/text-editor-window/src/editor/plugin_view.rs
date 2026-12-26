//! The changes of a view of a plugin, with the text and the cursor of the user in it.

use text_editor_text::{Change, Edit, Lock, Place, Selection, Selections, Text};

use super::pane_view::column;
use crate::file::File;
use crate::plugin_view::PluginView;

impl File {
    /// Creates the buffer for a view. `input` is the text of its input.
    pub(super) fn of_view(view: PluginView, input: &str, width: usize) -> Self {
        let mut file = Self::default();
        file.set_width(width);
        file.plugin_view = Some(Box::new(view));
        file.write_view(input);
        file
    }

    /// Replaces the view. The text in its input stays.
    pub(super) fn renew(&mut self, view: PluginView, input: &str) {
        let had_input = self.input_view().is_some();
        if had_input != view.has_input() {
            self.plugin_view = Some(Box::new(view));
            self.write_view(input);
            return;
        }
        let is_empty = had_input && self.input().is_empty();
        self.change_view(|old| *old = view);
        if is_empty {
            self.edit_input("", input, None);
        }
    }

    fn write_view(&mut self, input: &str) {
        let Some(view) = self.plugin_view.as_deref() else { return };
        let (text, has_input) = (view.text(), view.has_input());
        let input = if has_input { input } else { "" };
        self.document.load(Text::from((text + input).as_str()), &Change::default());
        self.guard();
        self.wrap_input();
        self.set_cursor(if has_input { self.document.text().len() } else { 0 });
    }

    /// Returns the view of a plugin if it has an input.
    pub fn input_view(&self) -> Option<&PluginView> {
        self.plugin_view.as_deref().filter(|view| view.has_input())
    }

    fn set_cursor(&mut self, position: usize) {
        self.document.select(&Selections::new(vec![Selection::cursor(position)]));
        self.follows = true;
    }

    /// Returns the position where the input starts.
    fn input_start(&self) -> usize {
        let height = self.input_view().map_or(0, PluginView::height);
        self.document.text().line_start(height)
    }

    /// Locks the lines of the plugin.
    fn guard(&mut self) {
        let has_input = self.input_view().is_some();
        let lock = if has_input { Lock::Before(self.input_start()) } else { Lock::All };
        self.document.set_lock(lock);
    }

    /// Returns the text of the input, which is empty in a view without one.
    pub fn input(&self) -> String {
        if self.input_view().is_none() {
            return String::new();
        }
        let text = self.document.text();
        text.slice(self.input_start()..text.len())
    }

    /// Whether the user has written something in the input of the view.
    pub fn has_text_of_user(&self) -> bool {
        !self.input().trim().is_empty()
    }

    /// Returns the position of the cursor in the input in bytes, or `None` above it.
    pub(super) fn cursor_in_input(&self) -> Option<usize> {
        self.input_view()?;
        let start = self.input_start();
        let before = self.document.text().slice(start..self.cursor().max(start));
        (self.cursor() >= start).then_some(before.len())
    }

    /// Moves the cursor to the end of the input if it is above it.
    pub fn go_to_input(&mut self) {
        if self.input_view().is_none() {
            return;
        }
        let start = self.input_start();
        if self.document.selections().iter().any(|selection| selection.range().start < start) {
            self.set_cursor(self.document.text().len());
        }
    }

    /// Replaces `old` at the start of the input, if the user has not changed it. The cursor moves to
    /// the byte `cursor` of the new text, or stays at its text.
    pub(super) fn edit_input(&mut self, old: &str, new: &str, cursor: Option<usize>) {
        let input = self.input();
        let Some(rest) = input.strip_prefix(old) else { return };
        if self.input_view().is_none() {
            return;
        }
        let new = if rest.is_empty() { new.strip_suffix('\n').unwrap_or(new) } else { new };
        let (start, at) = (self.input_start(), self.cursor());
        let (length, new_length) = (old.chars().count(), new.chars().count());
        if new != old
            && let Ok(change) = Change::new(vec![Edit::new(start..start + length, new)])
        {
            self.document.change(&change, None);
            self.wrap_input();
        }
        let at = match (cursor, at.checked_sub(start)) {
            (Some(cursor), _) => new.char_indices().take_while(|(byte, _)| *byte < cursor).count(),
            (None, Some(at)) if at >= length => at - length + new_length,
            (None, Some(at)) => at.min(new_length),
            // The user reads the lines above the input.
            (None, None) => return,
        };
        self.set_cursor(start + at);
    }

    /// Moves the cursor to a cell of a line. In a view with an input, the line becomes the first of
    /// the `rows` visible ones. If the rest fits into the window anyway, the cursor goes to the input.
    pub(super) fn go_to_cell(&mut self, line: usize, cell: usize, rows: usize) {
        self.view.rows = rows.max(1);
        let Some(view) = self.plugin_view.as_deref() else { return };
        let (line, has_input) = (line.min(view.height().saturating_sub(1)), view.has_input());
        if has_input && self.row_count() - line <= self.view.rows {
            self.set_cursor(self.document.text().len());
            return;
        }
        self.point_to_cell(line, cell);
        if has_input {
            self.view.show(line);
        }
    }

    /// Moves the cursor to a cell of a line.
    pub(super) fn point_to_cell(&mut self, line: usize, cell: usize) {
        let Some(view) = self.plugin_view.as_deref() else { return };
        let line = line.min(view.height().saturating_sub(1));
        let text = self.document.text().line(line).unwrap_or_default();
        let place = Place { line, column: column(&text, cell) };
        self.set_cursor(self.document.text().position(place));
    }

    /// Changes the lines of a view. The cursor stays at its item. In a view with an input, the
    /// visible lines keep their rows, also if lines are added before them.
    pub(super) fn change_view(&mut self, change: impl FnOnce(&mut PluginView)) {
        let cursor = self.document.text().place(self.cursor());
        let is_shown = self.view.shown().contains(&self.row_of_cursor());
        let (start, old_top) = (self.input_start(), self.view.first());
        let has_input = self.input_view().is_some();
        let writes = has_input && self.cursor() >= start;
        let Some(view) = self.plugin_view.as_deref_mut() else { return };
        let (first, still) = (view.mark(old_top), view.mark(cursor.line));
        change(view);
        let (top, line) = (view.find(&first), view.find(&still));
        let text = view.text();
        if has_input {
            let change = difference(&self.document.text().slice(0..start), &text);
            self.document.replace_start(start, &text, &change);
            self.guard();
            self.wrap_input();
            let mut new_top = old_top;
            if !writes || !is_shown {
                let moved = (old_top + line).saturating_sub(cursor.line);
                new_top = if is_shown { moved } else { top };
            }
            self.view.show(new_top);
        } else if self.document.text().to_string() != text {
            self.document.load(Text::from(text.as_str()), &Change::default());
        }
        // Fewer lines than before still fill the window.
        let last = self.row_count().saturating_sub(self.view.rows);
        self.view.show(self.view.first().min(last));
        self.follows |= is_shown && (writes || !has_input);
        let selections = self.document.selections();
        let is_cursor = selections.len() == 1 && selections.primary().is_empty();
        if !has_input || !writes && is_cursor {
            let position = self.document.text().position(Place { line, ..cursor });
            self.document.select(&Selections::new(vec![Selection::cursor(position)]));
        }
    }
}

/// Returns the change between two strings, without their common start and end.
fn difference(old: &str, new: &str) -> Change {
    let same = old.chars().zip(new.chars()).take_while(|(one, other)| one == other);
    let start = same.count();
    let (length, new_length) = (old.chars().count(), new.chars().count());
    let most = length.min(new_length) - start;
    let same = old.chars().rev().zip(new.chars().rev()).take(most);
    let end = same.take_while(|(one, other)| one == other).count();
    let inserted: String = new.chars().skip(start).take(new_length - start - end).collect();
    Change::new(vec![Edit::new(start..length - end, inserted)]).unwrap_or_default()
}
