use text_editor_protocol::{Answer, Call, FileId, Problem};
use text_editor_text::{Change, Edit, Selection, Selections, Side};

use super::{Editor, Effect, Waiting};
use crate::command::Command;
use crate::completion::{List, ListPane, Places};
use crate::file::{Meeting, is_part};

/// A pending request for completions.
#[derive(Clone, Copy, Debug)]
pub struct Asked {
    call: u64,
    pub start: usize,
}

impl Editor {
    pub(super) fn close_list(&mut self) {
        self.list = None;
        self.asked = None;
    }

    /// Returns whether the cursor is still in the name that starts at `start`, outside comments and
    /// strings.
    fn is_in_name(&self, start: usize) -> bool {
        let (document, cursor) = (self.document(), self.file().cursor());
        if document.selections().len() != 1 || start > cursor {
            return false;
        }
        let letters = document.text().slice(start..cursor);
        let before = document.text().slice(start.saturating_sub(2)..start);
        let goes_on = before.ends_with('.') || before == "::";
        letters.chars().all(is_part)
            && (goes_on || !letters.is_empty())
            && !self.file().is_prose(start)
    }

    /// Opens or filters the completion list after a typed character.
    pub(super) fn complete_typed(&mut self, character: char) -> Vec<Effect> {
        if !is_part(character) {
            self.close_list();
        }
        self.complete(matches!(character, '.' | ':') || is_part(character))
    }

    /// Filters the completion list by the typed prefix, and requests a new list if `asks` is set or
    /// if nothing in the old one matches. A longer prefix can match completions that the host left
    /// out before, such as names that need an import.
    pub(super) fn complete(&mut self, asks: bool) -> Vec<Effect> {
        let cursor = self.file().cursor();
        let had_list = self.list.is_some();
        if let Some(mut list) = self.list.take()
            && self.is_in_name(list.start)
            && list.filter(self.document().text(), cursor)
        {
            self.list = Some(list);
            if !asks {
                return Vec::new();
            }
        }
        let start = self.file().name_start(cursor);
        let Some(id) = self.file().id().filter(|_| asks || had_list) else { return Vec::new() };
        if !self.is_in_name(start) {
            self.asked = None;
            return Vec::new();
        }
        if self.asked.is_some_and(|asked| asked.start == start) {
            return Vec::new();
        }
        self.asked = Some(Asked { call: self.next_call, start });
        let waiting = Waiting::Entries { revision: self.file().revision };
        vec![self.send(Call::Complete { file: id, position: cursor }, waiting)]
    }

    pub(super) fn receive_entries(
        &mut self,
        call: u64,
        revision: u64,
        result: Result<Answer, Problem>,
    ) -> Vec<Effect> {
        let Some(Asked { start, .. }) = self.asked.take_if(|asked| asked.call == call) else {
            return Vec::new();
        };
        if !self.is_in_name(start) || self.prompt.is_some() || self.in_pane {
            return Vec::new();
        }
        let file = self.file();
        let has_changed = file.revision != revision;
        if let Ok(Answer::Entries { list: id, mut entries }) = result {
            entries.retain_mut(|entry| {
                let start = file.moved(entry.range.start, revision, Side::Before);
                let end = file.moved(entry.range.end, revision, Side::After);
                entry.range = start.unwrap_or(usize::MAX)..end.unwrap_or(usize::MAX);
                entry.range.end <= file.document.text().len()
            });
            let mut list = List::new(id, start, entries);
            if list.filter(file.document.text(), file.cursor()) {
                if let Some(old) = &self.list {
                    list.keep_choice(old);
                }
                self.list = Some(list);
            }
        } else if result != Err(Problem::Outdated) {
            return Vec::new();
        }
        // The characters that were typed since the request can match other completions.
        if has_changed { self.complete(true) } else { Vec::new() }
    }

    /// Runs a command that has another meaning while the completion list is open or placeholders
    /// remain. Returns `None` if the command has its usual meaning.
    pub(super) fn run_in_list(&mut self, command: Command, extend: bool) -> Option<Vec<Effect>> {
        let goes_back = command == Command::Outdent;
        if goes_back && self.list.is_some() {
            self.close_list();
            if self.places.is_none() {
                return Some(Vec::new());
            }
        }
        if let Some(list) = &mut self.list {
            match command {
                Command::Indent => return Some(self.accept()),
                Command::Up | Command::Down if !extend => list.choose(command == Command::Down),
                Command::Cancel => self.close_list(),
                _ => return None,
            }
            return Some(Vec::new());
        }
        if (goes_back || command == Command::Indent)
            && let Some(places) = &mut self.places
        {
            if places.step(!goes_back) || goes_back {
                self.select_place();
                return Some(Vec::new());
            }
            self.places = None;
        }
        None
    }

    /// Accepts the completion in a visible row of the list.
    pub fn click_list(&mut self, row: usize) -> Vec<Effect> {
        if !self.list.as_mut().is_some_and(|list| list.choose_row(row)) {
            return Vec::new();
        }
        self.stop_motion();
        self.message.clear();
        self.file_mut().follows = true;
        let effects = self.accept();
        self.leave_places();
        effects
    }

    /// Inserts the selected completion, and requests its import, which is added later.
    fn accept(&mut self) -> Vec<Effect> {
        let list = self.list.take();
        self.asked = None;
        let Some((entry, chosen)) = list.as_ref().and_then(List::chosen) else {
            return Vec::new();
        };
        let (Some(file), Some(list)) = (self.file().id(), &list) else { return Vec::new() };
        let revision = self.file().revision;

        let start = chosen.range.start;
        let end = chosen.range.end.max(self.file().cursor());
        let edit = Edit::new(start..end, chosen.text.as_str());
        let Ok(change) = Change::new(vec![edit]) else { return Vec::new() };
        let edits = self.change(self.current, &change, None);
        let step = self.document().step();
        // The host must receive this request before the edit, because the positions in the response
        // refer to the document before the edit.
        let import = Call::Import { file, list: list.id, entry };
        let mut effects = vec![self.send(import, Waiting::Import { file, revision, step })];
        effects.extend(edits);

        let after = start + chosen.text.chars().count();
        let places = chosen.stops.iter();
        let places =
            places.map(|stop| (start + stop.start).min(after)..(start + stop.end).min(after));
        let places: Vec<_> = places.collect();
        let first = places.first().cloned().unwrap_or(after..after);
        // A completion without placeholders keeps the current ones, because it can be inside one.
        if places.len() > 1 {
            self.places = Some(Places::new(places));
        }
        self.select(Selection { anchor: first.start, head: first.end });
        effects
    }

    pub(super) fn receive_import(
        &mut self,
        id: FileId,
        revision: u64,
        step: usize,
        result: Result<Answer, Problem>,
    ) -> Vec<Effect> {
        let (Some(index), Ok(Answer::Change(change))) = (self.index(id), result) else {
            return Vec::new();
        };
        if !self.files[index].document.has_step(step) {
            return Vec::new();
        }
        if let Some(change) = self.files[index].today(&change, revision, Meeting::Next) {
            return self.change(index, &change, Some(step));
        }
        self.message = "The import was not added, because the file was edited".into();
        Vec::new()
    }

    fn select_place(&mut self) {
        let Some(place) = self.places.as_ref().map(Places::current) else { return };
        self.select(Selection { anchor: place.start, head: place.end });
    }

    fn select(&mut self, selection: Selection) {
        self.file_mut().document.select(&Selections::new(vec![selection]));
    }

    /// Removes the placeholders if the selection is no longer inside the current one.
    pub(super) fn leave_places(&mut self) {
        let Some(place) = self.places.as_ref().map(Places::current) else { return };
        let selections = self.document().selections();
        let range = selections.primary().range();
        if selections.len() != 1 || range.start < place.start || range.end > place.end {
            self.places = None;
        }
    }

    pub(super) fn list_pane(&mut self) -> Option<ListPane> {
        if self.prompt.is_some() {
            return None;
        }
        let file = &self.files[self.current];
        let list = self.list.as_mut()?;
        let (row, _) = file.view.cell(file.document.text(), file.cursor())?;
        // A long name can start in the row above, and the list is then at the edge.
        let start = file.view.cell(file.document.text(), list.start);
        let cell = start.filter(|(own, _)| *own == row).map_or(0, |(_, cell)| cell);
        list.pane((row, cell), file.view.rows, file.view.cells)
    }
}
