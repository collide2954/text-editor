use std::collections::HashMap;

use text_editor_protocol::{Answer, Call, Folder, ItemKind, Problem};
use text_editor_text::{Change, Lock, Place, Selection, Selections, Text};

use super::prompts::{Prompt, Purpose};
use super::reading::Cover;
use super::{Editor, Effect, Waiting, explain};
use crate::command::Command;
use crate::file::File;
use crate::key::Key;
use crate::listing::{FLAG, Line, Listing, MARK};
use crate::path;

/// The action after the host has read a folder.
#[derive(Clone, Debug)]
pub enum Reading {
    /// Shows the folder, with the cursor on the path `on`.
    Show { on: Option<String> },
    /// Updates the listing with the path `listing`. `folder` is its own folder or one that is
    /// expanded in it.
    Renew { listing: String, folder: String },
}

impl Editor {
    /// Returns whether a listing has the keyboard focus and its names are read-only.
    pub(super) fn in_listing(&self) -> bool {
        !self.in_pane && self.file().listing.as_ref().is_some_and(|listing| !listing.is_typed())
    }

    /// Returns the key bindings of the listing, which take precedence over the usual ones.
    pub(super) fn own_keys(&self) -> Option<&HashMap<Vec<Key>, Command>> {
        if self.in_pane && self.covering_view().is_some() {
            return Some(&self.view_keys);
        }
        if self.file().commit_message().is_some()
            && (!self.in_pane || self.cover == Some(Cover::Diff))
        {
            return Some(&self.git_view.message_keys);
        }
        if self.in_git_status() {
            return Some(&self.git_view.status_keys);
        }
        if self.in_log() {
            return Some(&self.git_view.log_keys);
        }
        if self.in_commit() {
            return Some(&self.git_view.commit_keys);
        }
        if self.in_pane {
            return self.in_terminal().then_some(&self.terminal_keys);
        }
        if self.lists_plugins() {
            return Some(&self.plugin_list_keys);
        }
        if let Some(view) = &self.file().plugin_view {
            return Some(if view.has_input() { &self.input_keys } else { &self.view_keys });
        }
        if self.in_results() {
            return Some(&self.result_keys);
        }
        let listing = self.file().listing.as_ref()?;
        Some(if listing.is_typed() { &self.name_keys } else { &self.listing_keys })
    }

    /// Returns the listed folder, the top folder of the repository in the Git view, or else the folder
    /// of the current file.
    pub(super) fn folder(&self) -> Option<&str> {
        let file = self.file();
        if let Some(git) = &file.git {
            return Some(git.folder());
        }
        if let Some(results) = &file.results {
            return Some(&results.root);
        }
        match &file.listing {
            Some(listing) => Some(listing.path()),
            None => path::folder(file.path()),
        }
    }

    /// Lists the folder from the prompt. Without an input, this is the folder of the current file,
    /// or for `*scratch*` the current folder of the host.
    pub(super) fn list_typed(&mut self, typed: &str) -> Vec<Effect> {
        let folder = self.folder();
        let wanted = match (typed, folder) {
            ("", None) => ".".into(),
            _ => path::from_prompt(folder, typed),
        };
        self.list(wanted, None)
    }

    /// Lists a folder in the current pane, with the cursor on the path `on`.
    fn list(&mut self, folder: String, on: Option<String>) -> Vec<Effect> {
        vec![self.send(Call::List { path: folder }, Waiting::Folder(Reading::Show { on }))]
    }

    /// Lists the parent folder of the current file or listing, with the cursor on this file or
    /// folder.
    pub(super) fn list_around(&mut self) -> Vec<Effect> {
        let here = self.file().path().to_owned();
        match path::folder(&here) {
            Some(folder) => self.list(folder.to_owned(), Some(here)),
            None if here.is_empty() => self.list(".".into(), None),
            None => {
                self.message = "No parent folder".into();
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
            // Another program may have removed an expanded folder.
            (Reading::Renew { listing, folder }, Err(_)) if listing != folder => {
                self.renew(&listing, |listing| {
                    listing.fold(&folder);
                });
                Vec::new()
            }
            (Reading::Renew { folder, .. }, Err(problem)) => {
                self.message = format!("Could not read {folder} again: {}", explain(&problem));
                Vec::new()
            }
            (Reading::Show { .. }, Err(problem)) => {
                self.message = explain(&problem);
                Vec::new()
            }
            (_, Ok(_)) => Vec::new(),
        }
    }

    /// Shows a folder that the host has read. If the folder already has a listing, this updates it,
    /// unless its names are editable.
    pub(super) fn show_folder(&mut self, folder: Folder, on: Option<String>) -> Vec<Effect> {
        let path = folder.path.clone();
        let is_new = self.with_path(&path).is_none();
        let index = self.add_folder(folder);
        if let Some(on) = on {
            self.files[index].go_to(&on);
        }
        if self.prompt.is_some() {
            self.late = Some(path.clone());
        } else {
            self.show(index);
            self.in_pane = false;
        }
        let index = self.with_path(&path);
        index.map_or_default(|index| self.read_again(index, is_new))
    }

    /// Adds a listing, or updates the old one, and returns its index.
    pub(super) fn add_folder(&mut self, folder: Folder) -> usize {
        let path = folder.path.clone();
        if let Some(old) = self.with_path(&path) {
            self.renew(&path, |listing| listing.receive(folder.path, folder.items));
            return old;
        }
        let branch = self.branch_near(&path);
        let mut file = File::of_folder(folder);
        if let Some(listing) = &mut file.listing {
            listing.branch = branch;
        }
        self.files.push(file);
        self.files.len() - 1
    }

    /// Requests the Git status of a listing, and unless the listing is new, the contents of its
    /// expanded folders. The caller reads the listed folder itself.
    pub(super) fn read_again(&mut self, index: usize, is_new: bool) -> Vec<Effect> {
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

    /// Refreshes the current listing. Does nothing if the pane shows a file.
    pub(super) fn refresh(&mut self) -> Vec<Effect> {
        self.refresh_at(self.current)
    }

    /// Refreshes the listings in all panes.
    pub(super) fn refresh_visible(&mut self) -> Vec<Effect> {
        let mut effects = self.refresh();
        let is_other = |index: &usize| *index != self.current && self.files[*index].is_visible();
        let others: Vec<_> = (0..self.files.len()).filter(is_other).collect();
        effects.extend(others.into_iter().flat_map(|index| self.refresh_at(index)));
        effects
    }

    /// Refreshes a listing, unless its names are editable.
    pub(super) fn refresh_at(&mut self, index: usize) -> Vec<Effect> {
        let file = &self.files[index];
        if file.git_status().is_some() {
            return self.refresh_status();
        }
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

    /// Changes the listing with this path, if it is still open and its names are read-only. A search
    /// in the listing continues, and its saved positions stay on their files.
    fn renew(&mut self, path: &str, change: impl FnOnce(&mut Listing)) {
        let index = self.with_path(path).filter(|&index| !self.files[index].is_typed());
        let Some(index) = index else { return };
        let is_shown = index == self.current && !self.in_pane;
        let file = &mut self.files[index];
        let Some(Prompt { purpose: Purpose::Search(search), .. }) =
            self.prompt.as_mut().filter(|_| is_shown)
        else {
            file.change_listing(change);
            return;
        };
        let (old, old_text) = (file.listing.clone(), file.document.text().clone());
        file.change_listing(change);
        search.relocate(|position| {
            let Place { line, column } = old_text.place(position);
            let here = old.as_ref().and_then(|old| old.line(line));
            let new = file.listing.as_ref().zip(here).and_then(|(new, here)| new.find(&here.path));
            file.document.text().position(Place { line: new.unwrap_or(line), column })
        });
        if !file.document.text().is_same_version(&old_text) {
            self.search_again();
        }
    }

    /// Returns the file at the cursor, or shows a message if the line does not have one.
    pub(super) fn here_in_listing(&mut self) -> Option<Line> {
        let line = self.file().line_here().cloned();
        if line.is_none() {
            self.message = "No file on this line".into();
        }
        line
    }

    /// Runs a `dired` command.
    pub(super) fn run_in_listing(&mut self, command: Command) -> Vec<Effect> {
        if self.file().listing.is_none() || self.in_pane {
            self.message = "This command works only in a dired listing".into();
            return Vec::new();
        }
        let is_for_names = matches!(command, Command::DiredFinishNames | Command::DiredStopNames);
        if is_for_names != self.file().is_typed() {
            let message =
                if is_for_names { "Press C-x C-q first to edit the names" } else { FIRST_NAMES };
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
                self.message = "C-c C-c shows the renames, C-c C-k cancels".into();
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
                self.message = format!("Ignored files are {state}");
            }
            _ => return self.work(command),
        }
        Vec::new()
    }

    /// Marks the file at the cursor and moves to the next line, or marks each selected file. `None`
    /// removes the marks.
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
        // A selection that ends at the start of a line does not include that line.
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
                    self.message = format!("{} is not a regular file", line.item.name);
                    Vec::new()
                }
                _ => self.open(&line.path),
            },
            None => Vec::new(),
        }
    }

    /// Expands the folder at the cursor in place, or collapses it.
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

const FIRST_NAMES: &str = "Apply (C-c C-c) or discard (C-c C-k) the edited names first";

impl File {
    /// Creates the listing of a folder, with the cursor on its first file.
    pub fn of_folder(folder: Folder) -> Self {
        let mut file = Self::default();
        file.listing = Some(Box::new(Listing::new(folder)));
        file.write_listing();
        file.document.set_lock(Lock::All);
        file.put_cursor(1);
        file
    }

    /// Returns whether the names in the listing are editable.
    pub fn is_typed(&self) -> bool {
        self.listing.as_ref().is_some_and(|listing| listing.is_typed())
    }

    /// Makes the names in the listing editable.
    fn edit_names(&mut self) {
        let text = self.document.text().clone();
        if let Some(listing) = &mut self.listing {
            listing.type_names(&text.to_string());
            self.document.load(text, &Change::default());
            self.document.set_lock(Lock::Lines { from: 1 });
        }
    }

    /// Restores the old names and makes the listing read-only.
    fn stop_names(&mut self) {
        self.keep_names();
        self.change_listing(|_| {});
    }

    /// Makes the listing read-only. The document keeps the edited names until the host has read the
    /// folder again.
    pub fn keep_names(&mut self) {
        if let Some(listing) = &mut self.listing {
            listing.stop_names();
            self.document.set_lock(Lock::All);
        }
    }

    /// Changes the listing. The cursor moves to `Listing::goal` if that path is in the listing.
    /// Otherwise it stays on its file, or on its line if the file is gone.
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

    /// Writes the names of the listing into the document. Returns whether the document changed.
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

    /// Moves the cursor to the file with this path, if it is in the listing.
    pub fn go_to(&mut self, path: &str) {
        if let Some(line) = self.listing.as_ref().and_then(|listing| listing.find(path)) {
            self.put_cursor(line);
        }
    }

    /// Returns the zero-based line number of the cursor.
    fn line_number(&self) -> usize {
        self.document.text().place(self.cursor()).line
    }

    /// Returns the file of the listing at the cursor.
    pub fn line_here(&self) -> Option<&Line> {
        self.listing.as_ref()?.line(self.line_number())
    }
}
