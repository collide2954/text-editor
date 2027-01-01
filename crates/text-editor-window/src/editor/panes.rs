//! The panes of the window: how they open and close, and which one has the keyboard focus.

use super::prompts::Prompt;
use super::{Editor, Effect, Waiting};
use crate::command::Command;
use crate::documentation::Documentation;
use crate::file::File;
use crate::mode::ModeLine;
use crate::panes::{Direction, Extent, Layout, PaneId, Panes, Slot};
use crate::screen::{FilePane, Pane};
use crate::terminal::height;
use text_editor_protocol::Call;

/// The cells of a pane beside its text, for the line numbers and the marks on both sides.
const BESIDE_TEXT: usize = 8;

impl Editor {
    /// Returns the pane with the keyboard focus.
    pub(super) const fn focus(&self) -> Slot {
        if self.in_pane { Slot::Tool } else { Slot::File(self.panes.current) }
    }

    pub(super) fn has_pane(&self) -> bool {
        self.shows_terminal() || self.cover.is_some()
    }

    pub(super) fn shows_terminal(&self) -> bool {
        self.terminal.as_ref().is_some_and(|terminal| !terminal.is_hidden)
    }

    /// Adds or removes the tool pane, and brings back the pane of the current file when it gets the focus
    /// from a tool pane that fills the window.
    pub(super) fn settle_panes(&mut self) {
        let has_tool = self.has_pane();
        if has_tool && !self.panes.has(Slot::Tool) {
            self.panes.add_tool();
        }
        if !self.in_pane && !self.panes.has(Slot::File(self.panes.current)) {
            self.panes.add_current();
        }
        if !has_tool && self.panes.has(Slot::Tool) {
            if !self.panes.has_tool_below() {
                self.leaving = None;
            }
            self.panes.close(Slot::Tool);
        }
    }

    /// Returns the panes with the tool pane, also while it is closed.
    pub(super) fn panes_with_tool(&self) -> Panes {
        let mut panes = self.panes.clone();
        if !panes.has(Slot::Tool) {
            panes.add_tool();
        }
        panes
    }

    /// Returns the areas of the panes in the window.
    pub(super) fn layout(&self) -> Layout {
        let (rows, cells) = self.size;
        let tool = self.covering().map_or_else(|| height(rows), Documentation::rows);
        self.panes.layout(Extent { rows, shown: rows, cells }, tool, self.focus())
    }

    /// Returns the largest size of the tool pane, which it also gets when it opens.
    pub(super) fn tool_extent(&self) -> Extent {
        let (rows, cells) = self.size;
        let extent = Extent { rows, shown: rows, cells };
        let layout = self.panes_with_tool().layout(extent, height(rows), Slot::Tool);
        layout.find(Slot::Tool).unwrap_or(extent)
    }

    /// Returns the number of rows of the tool pane that the list above the minibuffer covers.
    pub(super) fn covered_rows(&self) -> usize {
        let (rows, cells) = self.size;
        let shown = rows.saturating_sub(self.guide_rows(rows).len()).max(1);
        let extent = Extent { rows, shown, cells };
        let own = self.panes.layout(extent, height(rows), self.focus()).find(Slot::Tool);
        own.map_or(0, |own| own.rows - own.shown)
    }

    pub(super) fn pane_height(&self) -> usize {
        self.tool_extent().rows
    }

    /// Returns the size of the pane of the current file.
    pub(super) fn file_extent(&self) -> Extent {
        let (rows, cells) = self.size;
        let own = self.layout().find(Slot::File(self.panes.current));
        own.unwrap_or(Extent { rows, shown: rows, cells })
    }

    /// Returns the width of the narrowest pane that shows a file. For a hidden file, this is the pane that
    /// would show it.
    pub(super) fn width_of(&self, index: usize) -> usize {
        let layout = self.layout();
        let panes = self.files[index].panes();
        let widths = panes.filter_map(|pane| Some(layout.find(Slot::File(pane))?.cells));
        widths.min().unwrap_or_else(|| self.file_extent().cells)
    }

    /// Runs a command that opens, closes or selects a pane.
    pub(super) fn run_on_panes(&mut self, command: Command) {
        self.settle_panes();
        match command {
            Command::SplitBelow => self.split(Direction::Below),
            Command::SplitRight => self.split(Direction::Beside),
            Command::ClosePane => self.close_pane(),
            Command::OnlyPane => self.close_other_panes(),
            Command::BalancePanes => self.panes.balance(),
            _ => self.go_to_next_pane(),
        }
        self.settle_panes();
    }

    /// Divides the pane with the keyboard focus. The new pane shows the current file, and the focus stays.
    fn split(&mut self, direction: Direction) {
        let slot = self.focus();
        let extent = self.layout().find(slot);
        if !extent.is_some_and(|extent| self.panes.has_room(extent, direction)) {
            self.message = "This pane is too small for a split".into();
        } else if self.panes.has(Slot::File(self.panes.current)) {
            let pane = self.panes.split(slot, direction);
            self.file_mut().split(pane);
        } else {
            self.panes.put_current(direction);
        }
    }

    fn close_pane(&mut self) {
        if self.in_pane {
            self.hide_tool();
            return;
        }
        let pane = self.panes.current;
        let Some(next) = self.panes.close(Slot::File(pane)) else {
            self.message = "This is the only pane".into();
            return;
        };
        let others: Vec<_> = self.panes.others().collect();
        let next = match next {
            Slot::File(next) => Some(next),
            Slot::Tool => others.first().copied(),
        };
        match next {
            Some(next) => {
                self.focus_pane(next);
                self.leave_pane(pane);
            }
            // The tool pane fills the window now, and the file returns when it closes.
            None => self.enter_pane(),
        }
    }

    /// Closes all panes but the one with the keyboard focus. The terminal continues without a pane.
    fn close_other_panes(&mut self) {
        let others: Vec<_> = self.panes.others().collect();
        if others.is_empty() && self.panes.slots().len() == 1 {
            self.message = "This is the only pane".into();
        }
        if !self.in_pane {
            self.hide_tool();
        }
        self.panes.close_others(self.focus());
        for pane in others {
            self.leave_pane(pane);
        }
    }

    /// Closes the tool pane, and moves the focus to the file. The terminal continues without a pane.
    fn hide_tool(&mut self) {
        let is_below = self.panes.has_tool_below();
        if self.cover.is_some() {
            self.close_documentation();
        }
        if self.shows_terminal() {
            let pane = self.terminal_pane(self.pane_height());
            self.leaving = self.leaving.take().or(pane.map(Pane::Terminal));
        }
        if let Some(terminal) = &mut self.terminal {
            terminal.is_hidden = true;
        }
        self.leaving.take_if(|_| !is_below);
        self.in_pane = false;
    }

    fn go_to_next_pane(&mut self) {
        match self.panes.after(self.focus()) {
            Slot::File(pane) => self.focus_pane(pane),
            Slot::Tool => self.enter_pane(),
        }
    }

    /// Closes a pane without the focus in its file.
    fn leave_pane(&mut self, pane: PaneId) {
        if let Some(index) = self.file_in(pane) {
            self.files[index].leave(pane);
        }
    }

    pub(super) fn file_in(&self, pane: PaneId) -> Option<usize> {
        self.files.iter().position(|file| file.is_in(pane))
    }

    /// Moves the keyboard focus to a pane with a file.
    pub(super) fn focus_pane(&mut self, pane: PaneId) {
        self.end_search();
        self.drop_command();
        self.in_pane = false;
        if pane == self.panes.current {
            return;
        }
        let Some(index) = self.file_in(pane) else { return };
        self.panes.current = pane;
        self.files[index].focus(pane);
        self.put_in_front(index);
    }

    /// Moves the keyboard focus to a pane with a file, for a click in it. Returns `false` if a prompt keeps
    /// the focus.
    pub fn enter_file(&mut self, pane: PaneId) -> bool {
        if pane == self.panes.current {
            return true;
        }
        self.end_search();
        if self.prompt.is_some() || self.file_in(pane).is_none() {
            return false;
        }
        self.stop_motion();
        self.focus_pane(pane);
        true
    }

    /// Scrolls a pane with a file, which keeps the keyboard focus where it is.
    pub fn scroll_file(&mut self, pane: PaneId, lines: isize) {
        if pane == self.panes.current {
            self.scroll(lines);
        } else if let Some(index) = self.file_in(pane) {
            self.files[index].in_pane(pane, |file| file.scroll(lines));
        }
    }

    /// Moves the border between the two parts of a split. `second` is the new size of the second part, and
    /// `of` that of both.
    pub fn move_border(&mut self, split: usize, second: usize, of: usize) -> Vec<Effect> {
        let old = self.tool_extent().cells;
        self.panes.resize(split, second, of);
        self.stop_motion();
        self.close_letters();
        if self.in_pane && self.tool_extent().cells != old {
            // The lines of the pane are wrapped again, so the saved positions are not valid.
            self.end_search();
        }
        self.tell_sizes(false)
    }

    /// Sets the number of cells between two panes next to each other, which depends on the theme.
    pub const fn set_seam(&mut self, cells: usize) {
        self.panes.seam = cells;
    }

    /// Reports new sizes of the panes to the terminal and to the plugins with a view.
    pub(super) fn tell_sizes(&mut self, has_new_width: bool) -> Vec<Effect> {
        let mut effects: Vec<_> = self.resize_terminal().into_iter().collect();
        effects.extend(self.tell_widths(has_new_width));
        self.fit_plugin_list();
        effects
    }

    /// Sends the size of the terminal to the host, if the host has another one. A terminal that is
    /// still starting is resized after it has received its ID.
    pub(super) fn resize_terminal(&mut self) -> Option<Effect> {
        let (rows, cells) = self.terminal_size();
        let terminal = self.terminal.as_mut().filter(|terminal| !terminal.is_hidden)?;
        let id = terminal.id?;
        if (terminal.rows, terminal.cells) == (rows, cells) {
            return None;
        }
        (terminal.rows, terminal.cells) = (rows, cells);
        Some(self.send(Call::Resize { terminal: id, rows, cells }, Waiting::Nothing))
    }

    pub(super) fn terminal_size(&self) -> (u16, u16) {
        let number = |count| u16::try_from(count).unwrap_or(u16::MAX);
        let Extent { rows, cells, .. } = self.tool_extent();
        (number(rows), number(cells))
    }

    /// Fits the current file to its pane. `text` is the width of the text in a pane that fills the window.
    pub(super) fn fit_file(&mut self, layout: &Layout, text: usize, has_icons: bool) {
        let whole = layout.extent();
        let extent = layout.find(Slot::File(self.panes.current)).unwrap_or(whole);
        fit(self.file_mut(), extent, (whole.cells, text), has_icons);
    }

    /// Returns the panes with a file that do not have the keyboard focus last. `text` is the width of the
    /// text in a pane that fills the window, and `extra` the number of rows to add below the visible ones.
    pub(super) fn other_file_panes(
        &mut self,
        layout: &Layout,
        (text, extra): (usize, usize),
        has_icons: bool,
    ) -> Vec<FilePane> {
        let mut panes = Vec::new();
        for pane in self.panes.others() {
            let extent = layout.find(Slot::File(pane));
            let Some((extent, index)) = extent.zip(self.file_in(pane)) else { continue };
            let front = self.files[index].front();
            self.files[index].bring(pane);
            fit(&mut self.files[index], extent, (layout.extent().cells, text), has_icons);
            let file = &self.files[index];
            let shown = file.view.shown();
            let mode = ModeLine { servers: self.server_marks(file), ..file.mode(false) };
            panes.push(FilePane {
                pane,
                top: shown.start,
                rows: self.plain_rows(file, shown.start..shown.end + extra),
                is_listing: file.is_listing(),
                more_digits: file.more_digits(),
                mode,
            });
            self.files[index].bring(front);
        }
        panes
    }

    /// Whether the prompt shows its completions in the tool pane.
    pub(super) fn has_completions_pane(&self) -> bool {
        self.prompt.as_ref().is_some_and(Prompt::has_pane)
    }
}

/// Fits a file to a pane. A pane that is as wide as the window has `text` cells for its text.
fn fit(file: &mut File, extent: Extent, (window, text): (usize, usize), has_icons: bool) {
    let Extent { rows, shown, cells: width } = extent;
    let cells = if width == window { text } else { width.saturating_sub(BESIDE_TEXT) };
    file.fit(rows, cells.saturating_sub(file.more_digits()), width, has_icons);
    file.cover(rows - shown);
}
