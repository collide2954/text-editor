use std::collections::HashMap;

use text_editor_protocol::{Answer, Call, Folder, ItemKind, Problem};
use text_editor_text::{Change, Lock, Place, Selection, Selections, Text};

use super::prompts::Purpose;
use super::{Editor, Effect, Waiting, explain};
use crate::command::Command;
use crate::file::File;
use crate::key::Key;
use crate::listing::{FLAG, Line, Listing, MARK};
use crate::path;

/// What happens with a folder after the host has read it.
#[derive(Clone, Debug)]
pub enum Reading {
    /// It shows, with the cursor on a path in it.
    Show { on: Option<String> },
    /// It is news for the listing with the first path. The second one is the folder itself, or one
    /// that is open in place.
    Renew { listing: String, folder: String },
}

impl Editor {
    /// Whether the keys go to a listing, and not into its names.
    pub(super) fn in_listing(&self) -> bool {
        !self.in_pane && self.file().listing.as_ref().is_some_and(|listing| !listing.is_typed())
    }

    /// The keys that go before those of a file.
    pub(super) fn own_keys(&self) -> Option<&HashMap<Vec<Key>, Command>> {
        if self.in_pane {
            return None;
        }
        if self.file().talk.is_some() {
            return Some(if self.in_chats() { &self.chats_keys } else { &self.chat_keys });
        }
        let listing = self.file().listing.as_ref()?;
        Some(if listing.is_typed() { &self.name_keys } else { &self.listing_keys })
    }

    /// The folder where the user is.
    pub(super) fn folder(&self) -> Option<&str> {
        let file = self.file();
        match &file.listing {
            Some(listing) => Some(listing.path()),
            None => path::folder(file.path()),
        }
    }

    pub(super) fn ask_for_folder(&mut self) {
        let label = match self.folder() {
            Some(folder) => format!("Dired (default {folder}): "),
            None => "Dired: ".into(),
        };
        self.ask(label, Purpose::ListFolder);
    }

    /// Lists the folder that the user wrote, or else the present one.
    pub(super) fn list_typed(&mut self, typed: &str) -> Vec<Effect> {
        let folder = self.folder();
        let wanted = match (typed, folder) {
            ("", Some(folder)) => folder.to_owned(),
            ("", None) => return Vec::new(),
            _ => path::meant(folder, typed),
        };
        self.list(wanted, None)
    }

    /// Lists a folder in the present pane, with the cursor on a path in it.
    fn list(&mut self, folder: String, on: Option<String>) -> Vec<Effect> {
        vec![self.send(Call::List { path: folder }, Waiting::Folder(Reading::Show { on }))]
    }

    /// Lists the folder around the present file or listing, with the cursor on that.
    pub(super) fn list_around(&mut self) -> Vec<Effect> {
        let here = self.file().path().to_owned();
        match path::folder(&here) {
            Some(folder) => self.list(folder.to_owned(), Some(here)),
            None if here.is_empty() => self.list(".".into(), None),
            None => {
                self.message = "No folder is above this one".into();
                Vec::new()
            }
        }
    }

    pub(super) fn receive_folder(
        &mut self,
        reading: Reading,
        result: Result<Answer, Problem>,
    ) -> Vec<Effect> {
        match (reading, result) {
            (Reading::Show { on }, Ok(Answer::Folder(folder))) => self.show_folder(folder, on),
            (Reading::Renew { listing, folder }, Ok(Answer::Folder(Folder { items, .. }))) => {
                self.renew(&listing, |listing| listing.receive(folder, items));
                Vec::new()
            }
            // Another program can have removed a folder that is open in place.
            (Reading::Renew { listing, folder }, Err(_)) if listing != folder => {
                self.renew(&listing, |listing| {
                    listing.fold(&folder);
                });
                Vec::new()
            }
            (_, Err(problem)) => {
                self.message = explain(&problem);
                Vec::new()
            }
            (_, Ok(_)) => Vec::new(),
        }
    }

    /// Shows a folder that the host has read, in its old listing if there is one.
    pub(super) fn show_folder(&mut self, folder: Folder, on: Option<String>) -> Vec<Effect> {
        let path = folder.path.clone();
        let old = self.with_path(&path);
        let index = old.unwrap_or_else(|| {
            self.files.push(File::of_folder(folder.clone()));
            self.files.len() - 1
        });
        let file = &mut self.files[index];
        if old.is_some() && !file.is_typed() {
            file.change_listing(|listing| listing.receive(folder.path, folder.items));
        }
        if let Some(on) = on {
            file.go_to(&on);
        }
        if self.prompt.is_some() {
            self.late = Some(path.clone());
        } else {
            self.show(index);
            self.in_pane = false;
        }
        let index = self.with_path(&path);
        index.map_or_default(|index| self.read_again(index, old.is_none()))
    }

    /// Asks for all that the host knows about a listing, except for what it has just told.
    fn read_again(&mut self, index: usize, is_new: bool) -> Vec<Effect> {
        let Some(listing) = &self.files[index].listing else { return Vec::new() };
        let path = listing.path().to_owned();
        let folders: Vec<_> = listing.folders().skip(1).cloned().collect();
        let folders = if is_new { Vec::new() } else { folders };
        let mut effects: Vec<_> =
            folders.into_iter().map(|folder| self.read_folder(&path, folder)).collect();
        let call = Call::Standings { folder: path.clone() };
        effects.push(self.send(call, Waiting::Standings { listing: path }));
        effects
    }

    fn read_folder(&mut self, listing: &str, folder: String) -> Effect {
        let reading = Reading::Renew { listing: listing.to_owned(), folder: folder.clone() };
        self.send(Call::List { path: folder }, Waiting::Folder(reading))
    }

    /// Reads the shown listing again, if there is one.
    pub(super) fn refresh(&mut self) -> Vec<Effect> {
        self.refresh_at(self.current)
    }

    /// Reads a listing again. While its names change, nothing else in it does.
    pub(super) fn refresh_at(&mut self, index: usize) -> Vec<Effect> {
        let file = &self.files[index];
        if file.listing.is_none() || file.is_typed() {
            return Vec::new();
        }
        let path = file.path().to_owned();
        self.preview_again();
        let mut effects = vec![self.read_folder(&path, path.clone())];
        effects.extend(self.read_again(index, false));
        effects
    }

    pub(super) fn receive_standings(&mut self, listing: &str, result: Result<Answer, Problem>) {
        if let Ok(Answer::Standings { branch, standings }) = result {
            self.renew(listing, |listing| listing.receive_standings(branch, standings));
        }
    }

    /// Changes the listing with a path, if it is still there and its names do not change.
    fn renew(&mut self, path: &str, change: impl FnOnce(&mut Listing)) {
        if let Some(index) = self.with_path(path).filter(|&index| !self.files[index].is_typed()) {
            self.files[index].change_listing(change);
        }
    }

    /// The file at the cursor.
    pub(super) fn here_in_listing(&mut self) -> Option<Line> {
        let line = self.file().line_here().cloned();
        if line.is_none() {
            self.message = "No file is on this line".into();
        }
        line
    }

    /// Runs a command of a listing.
    pub(super) fn run_in_listing(&mut self, command: Command) -> Vec<Effect> {
        if self.file().listing.is_none() || self.in_pane {
            self.message = "This command works in a listing of dired".into();
            return Vec::new();
        }
        let is_for_names = matches!(command, Command::DiredFinishNames | Command::DiredStopNames);
        if is_for_names != self.file().is_typed() {
            let message =
                if is_for_names { "C-x C-q starts the change of names" } else { FIRST_NAMES };
            message.clone_into(&mut self.message);
            return Vec::new();
        }
        match command {
            Command::DiredMark => self.mark_here(Some(MARK)),
            Command::DiredFlag => self.mark_here(Some(FLAG)),
            Command::DiredUnmark => self.mark_here(None),
            Command::DiredUnmarkBackward => {
                let line = self.file().line_number().saturating_sub(1);
                self.file_mut().put_cursor(line);
                self.change_shown(|listing| listing.mark(line..line + 1, None));
            }
            Command::DiredUnmarkAll => self.change_shown(Listing::unmark_all),
            Command::DiredToggleMarks => self.change_shown(Listing::toggle_marks),
            Command::DiredMarkFolders => self.change_shown(Listing::mark_folders),
            Command::DiredEditNames => {
                self.marking = false;
                self.file_mut().edit_names();
                self.message = "C-c C-c shows the new names, C-c C-k stops".into();
            }
            Command::DiredStopNames => {
                self.file_mut().stop_names();
                return self.refresh();
            }
            Command::DiredOpen => return self.open_here(),
            Command::DiredUnfold => return self.unfold_here(),
            Command::DiredUp => return self.list_around(),
            Command::DiredRefresh => return self.refresh(),
            Command::DiredPreview => self.turn_preview(),
            Command::DiredQuit => match self.others("").first() {
                Some(&index) => self.show(index),
                None => self.message = "No other file is open".into(),
            },
            Command::DiredDetails => self.change_shown(Listing::show_details),
            Command::DiredSort => self.change_shown(Listing::sort),
            Command::DiredHideIgnored => {
                let mut is_hidden = false;
                self.change_shown(|listing| is_hidden = listing.hide_ignored());
                let state = if is_hidden { "hidden" } else { "shown" };
                self.message = format!("What Git ignores is {state}");
            }
            _ => return self.work(command),
        }
        Vec::new()
    }

    /// Marks the file at the cursor and goes to the next one, or marks all selected ones.
    fn mark_here(&mut self, mark: Option<char>) {
        self.marking = false;
        let file = self.file();
        let selection = file.document.selections().primary();
        let text = file.document.text();
        let (first, last) =
            (text.place(selection.range().start), text.place(selection.range().end));
        let next = if selection.is_empty() {
            if self.here_in_listing().is_none() {
                return;
            }
            first.line + 1
        } else {
            text.place(selection.head).line
        };
        // A selection up to the start of a line does not have the line.
        let is_out = last.line > first.line && last.column == 0;
        let lines = first.line..last.line + usize::from(!is_out);
        self.change_shown(|listing| listing.mark(lines, mark));
        self.file_mut().put_cursor(next);
    }

    fn change_shown(&mut self, change: impl FnOnce(&mut Listing)) {
        self.file_mut().change_listing(change);
    }

    fn open_here(&mut self) -> Vec<Effect> {
        match self.here_in_listing() {
            Some(line) if line.is_folder() => self.list(line.path, None),
            Some(line) => match line.item.kind {
                ItemKind::Other => {
                    self.message = format!("{} is not a file with text", line.item.name);
                    Vec::new()
                }
                _ => self.open(&line.path),
            },
            None => Vec::new(),
        }
    }

    /// Opens the folder at the cursor in place, or closes it.
    fn unfold_here(&mut self) -> Vec<Effect> {
        let Some(line) = self.here_in_listing() else { return Vec::new() };
        if !line.is_folder() {
            self.message = format!("{} is not a folder", line.item.name);
            return Vec::new();
        }
        let mut was_open = false;
        self.change_shown(|listing| was_open = listing.fold(&line.path));
        if was_open {
            return Vec::new();
        }
        self.change_shown(|listing| listing.unfold(line.path.clone()));
        let listing = self.file().path().to_owned();
        vec![self.read_folder(&listing, line.path)]
    }
}

const FIRST_NAMES: &str = "First end the change of names with C-c C-c or C-c C-k";

impl File {
    /// A listing of a folder, with the cursor on its first file.
    pub fn of_folder(folder: Folder) -> Self {
        let mut file = Self::default();
        file.listing = Some(Box::new(Listing::new(folder)));
        file.write_listing();
        file.document.set_lock(Lock::All);
        file.put_cursor(1);
        file
    }

    /// Whether the names of the listing change as text.
    pub fn is_typed(&self) -> bool {
        self.listing.as_ref().is_some_and(|listing| listing.is_typed())
    }

    /// Lets the user change the names as text.
    fn edit_names(&mut self) {
        let text = self.document.text().clone();
        if let Some(listing) = &mut self.listing {
            listing.type_names(&text.to_string());
            self.document.load(text, &Change::default());
            self.document.set_lock(Lock::Lines { from: 1 });
        }
    }

    /// Brings the old names back.
    fn stop_names(&mut self) {
        self.keep_names();
        self.change_listing(|_| {});
    }

    /// Ends the change of names, and leaves the new ones in the text until the host has read the
    /// folder again.
    pub fn keep_names(&mut self) {
        if let Some(listing) = &mut self.listing {
            listing.stop_names();
            self.document.set_lock(Lock::All);
        }
    }

    /// Changes the listing. The cursor stays on its file, or else on its line, unless it has a goal.
    pub fn change_listing(&mut self, change: impl FnOnce(&mut Listing)) {
        let line = self.line_number();
        let Some(listing) = &mut self.listing else { return };
        let here = listing.line(line).map(|line| line.path.clone());
        change(listing);
        let goal = listing.goal.as_ref().and_then(|goal| listing.find(goal));
        if goal.is_some() {
            listing.goal = None;
        }
        let new = goal.or_else(|| here.and_then(|path| listing.find(&path))).unwrap_or(line);
        if self.write_listing() || new != line {
            self.put_cursor(new);
        }
        self.follows = true;
    }

    /// Writes the names of the listing into the text, and says whether that changed it.
    fn write_listing(&mut self) -> bool {
        let Some(listing) = &self.listing else { return false };
        let text = listing.text();
        let is_new = self.document.text().to_string() != text;
        if is_new {
            self.document.load(Text::from(text.as_str()), &Change::default());
        }
        is_new
    }

    fn put_cursor(&mut self, line: usize) {
        let text = self.document.text();
        let line = line.min(text.line_count() - 1);
        let cursor = Selection::cursor(text.position(Place { line, column: 0 }));
        self.document.select(&Selections::new(vec![cursor]));
        self.follows = true;
    }

    /// Puts the cursor on the file with a path, if it is there.
    pub fn go_to(&mut self, path: &str) {
        if let Some(line) = self.listing.as_ref().and_then(|listing| listing.find(path)) {
            self.put_cursor(line);
        }
    }

    /// The line of the text with the cursor.
    fn line_number(&self) -> usize {
        self.document.text().place(self.cursor()).line
    }

    /// The file of the listing at the cursor.
    pub fn line_here(&self) -> Option<&Line> {
        self.listing.as_ref()?.line(self.line_number())
    }
}
