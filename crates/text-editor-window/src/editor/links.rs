use text_editor_protocol::{Answer, Call, Problem};
use text_editor_text::{Place, Selection, Selections};

use super::{Editor, Effect, Opening, Waiting, explain};
use crate::documentation::Documentation;
use crate::link::Link;
use crate::terminal::first_row;

impl Editor {
    /// Moves the keyboard focus to the file, after a click on its mode line.
    pub fn click_mode(&mut self) -> Vec<Effect> {
        self.end_search();
        self.message.clear();
        self.in_pane = false;
        self.look_after_panes()
    }

    /// Moves the keyboard focus to the pane below the file. In a read-only document, this moves the
    /// cursor to the clicked cell, and [`Editor::release`] then opens a link there. In the
    /// terminal, this opens the link at the cell. In the completions of a prompt, this selects the one
    /// in the clicked row.
    pub fn click_pane(&mut self, at: Option<(usize, usize)>) -> Vec<Effect> {
        if let Some(effects) = self.click_completion(at) {
            return effects;
        }
        self.message.clear();
        self.enter_pane();
        let mut effects = Vec::new();
        if self.cover.is_some() || self.prompt.is_some() {
            if let Some((row, cell)) = at {
                self.point_in_pane(row, cell, false);
            }
        } else {
            let link = self.terminal.as_ref().zip(at).and_then(|(terminal, (row, cell))| {
                let covered = self.covered_rows();
                let row = row + first_row(&terminal.grid, self.pane_height(), covered);
                let mut links = terminal.links.iter();
                links.find(|link| link.row == row && link.cells.contains(&cell)).cloned()
            });
            effects = link.map_or_default(|link| self.follow_link(link));
        }
        effects.extend(self.look_after_panes());
        effects
    }

    /// Extends the selection in the read-only document to a row and a cell of the pane.
    pub fn select_in_pane(&mut self, row: usize, cell: usize) {
        if self.cover.is_none() {
            return;
        }
        self.message.clear();
        self.enter_pane();
        self.point_in_pane(row, cell, true);
        self.show_waiting();
    }

    fn point_in_pane(&mut self, row: usize, cell: usize, extend: bool) {
        if self.prompt.is_some() {
            return;
        }
        let Some(covering) = self.covering_mut() else { return };
        let head = covering.position(row, cell);
        let anchor = if extend { covering.document.selections().primary().anchor } else { head };
        covering.keep_place();
        covering.document.select(&Selections::new(vec![Selection { anchor, head }]));
        covering.marking = false;
        self.pressed = covering.link_in_pane(row, cell).filter(|_| anchor == head);
    }

    /// Opens the link at the cursor in the output of the terminal, or else the first one in the
    /// line.
    pub(super) fn open_link_here(&mut self) -> Vec<Effect> {
        if let Some(link) = self.covering().and_then(Documentation::link_here) {
            return self.follow_link(link);
        }
        self.message = "No file and line in this line of the output".into();
        Vec::new()
    }

    /// Opens the last link in the terminal, and with each repetition the one above it. After the
    /// first link, it starts again with the last one.
    pub(super) fn open_link(&mut self) -> Vec<Effect> {
        let Some(terminal) = &mut self.terminal else {
            self.message = "No terminal is open".into();
            return Vec::new();
        };
        let last = terminal.followed.filter(|last| *last > 0).unwrap_or(terminal.links.len());
        let Some(link) = last.checked_sub(1).and_then(|next| terminal.links.get(next)).cloned()
        else {
            self.message = "No file and line in the terminal output".into();
            return Vec::new();
        };
        terminal.followed = Some(last - 1);
        self.follow_link(link)
    }

    pub(super) fn follow_link(&mut self, link: Link) -> Vec<Effect> {
        let Some(terminal) = self.terminal.as_ref().and_then(|terminal| terminal.id) else {
            self.message = "No terminal is open".into();
            return Vec::new();
        };
        let place = Place { line: link.line - 1, column: link.column - 1 };
        vec![self.send(Call::Locate { terminal, path: link.path }, Waiting::Link(place))]
    }

    pub(super) fn receive_link(
        &mut self,
        place: Place,
        result: Result<Answer, Problem>,
    ) -> Vec<Effect> {
        let path = match result {
            Ok(Answer::Path(path)) => path,
            Ok(_) => return Vec::new(),
            Err(problem) => {
                self.message = explain(&problem);
                return Vec::new();
            }
        };
        let Some(index) = self.with_path(&path) else {
            return vec![self.send(Call::Open { path }, Waiting::Open(Opening::Link(place)))];
        };
        self.go_to_place(index, place);
        Vec::new()
    }

    /// Jumps to a line and a column of a file, and saves the current position for `go-back`.
    pub(super) fn go_to_place(&mut self, index: usize, place: Place) {
        if self.prompt.is_some() {
            return;
        }
        self.note_jump(self.file().cursor());
        let position = self.files[index].document.text().position(place);
        self.go_to(index, position);
    }
}
