//! The buffer with the results of a search in the project. An edit there changes the files, and an edit in
//! a file changes the results.

use std::collections::BTreeSet;

use text_editor_protocol::{Call, FileId, Problem};
use text_editor_text::{Change, Document, Lock, Place, Selection, Selections};

use super::{Editor, Effect, Opening, Waiting, explain};
use crate::file::File;
use crate::panes::PaneId;
use crate::results::{Gathered, Results, Seen, Typed};
use crate::screen::View;

const GONE: &str = "The file no longer has this line";

/// The results of an earlier search, for a search that is canceled.
#[derive(Debug)]
pub struct EarlierResults {
    results: Box<Results>,
    document: Document,
    view: View,
}

/// The files that did not get their changes from the results since the last key.
#[derive(Debug, Default)]
pub struct Unchanged {
    pub(super) entries: BTreeSet<usize>,
    /// The reason for the first file.
    reason: String,
}

impl Unchanged {
    /// Returns the message about the files, or an empty one.
    pub(super) fn message(&self) -> String {
        match self.entries.len() {
            0 | 1 => self.reason.clone(),
            count => format!("{count} files stay as they are. {}", self.reason),
        }
    }
}

impl File {
    /// Creates the buffer with the results of a search.
    pub(super) fn of_results(results: Results) -> Self {
        let mut own = Self::default();
        own.show_results(results);
        own
    }

    /// Replaces the results with those of another search, and returns the old ones.
    pub(super) fn show_results(&mut self, results: Results) -> Option<EarlierResults> {
        let mut document = Document::new(results.text().clone());
        document.set_lock(results.lock());
        let view = self.view.clone();
        let results = self.results.replace(Box::new(results));
        let document = self.replace_document(document);
        self.show_start();
        results.map(|results| EarlierResults { results, document, view })
    }

    /// Shows the results of an earlier search again.
    pub(super) fn restore_results(&mut self, earlier: EarlierResults) {
        let EarlierResults { results, document, view } = earlier;
        self.results = Some(results);
        self.replace_document(document);
        self.view.restore(&view, self.document.text());
    }
}

impl Editor {
    /// Returns the index of the buffer with the results.
    pub(super) fn results_index(&self) -> Option<usize> {
        self.files.iter().position(|file| file.results.is_some())
    }

    pub(super) fn results(&self) -> Option<&Results> {
        self.files.iter().find_map(|file| file.results.as_deref())
    }

    pub(super) fn results_mut(&mut self) -> Option<&mut Results> {
        self.files.iter_mut().find_map(|file| file.results.as_deref_mut())
    }

    pub(super) fn in_results(&self) -> bool {
        !self.in_pane && self.file().results.is_some()
    }

    /// Connects the open files with new results, or with none.
    pub(super) fn bind_all(&mut self) {
        for index in 0..self.files.len() {
            self.bind(index);
        }
    }

    /// Connects an open file with its lines in the results. Returns `false` if the results do not have
    /// the file, or if it has changed since the search.
    pub(super) fn bind(&mut self, index: usize) -> bool {
        let file = &self.files[index];
        let (path, text) = (file.path().to_owned(), file.document.text().clone());
        let step = file.document.step();
        let is_file = file.id().is_some();
        let found = self.results_mut().filter(|_| is_file).and_then(|results| {
            let entry = results.find(&path)?;
            results.open(entry, &text, step).then_some(entry)
        });
        self.files[index].found = found;
        found.is_some()
    }

    /// Connects a file that has just opened with the results, and makes the changes that wait for it.
    pub(super) fn bind_opened(&mut self, index: usize) -> Vec<Effect> {
        self.bind(index);
        let entry = self.files[index].found.filter(|entry| self.is_waiting_for(*entry));
        entry.map_or_default(|entry| self.write_found(entry))
    }

    fn is_waiting_for(&self, entry: usize) -> bool {
        self.results().is_some_and(|results| results.waiting().any(|waiting| waiting == entry))
    }

    /// Brings the changes of the results to their files.
    pub(super) fn follow_results(&mut self, index: usize, changes: &[Change]) -> Vec<Effect> {
        let file = &mut self.files[index];
        let (text, step) = (file.document.text().clone(), file.document.step());
        let Some(results) = &mut file.results else { return Vec::new() };
        let entries = results.follow(changes, &text, step);
        entries.into_iter().flat_map(|entry| self.write_found(entry)).collect()
    }

    /// Makes the changes of the results in a file. If the file is not open yet, the host opens it first.
    fn write_found(&mut self, entry: usize) -> Vec<Effect> {
        let Some(path) = self.results().map(|results| results.path(entry).to_owned()) else {
            return Vec::new();
        };
        let Some(index) = self.with_path(&path) else {
            let mut effects = self.ensure_host();
            if self.results_mut().is_some_and(|results| results.start_opening(entry)) {
                effects.push(self.open_found(path));
            }
            return effects;
        };
        if self.files[index].found != Some(entry) && !self.bind(index) {
            let file = &self.files[index];
            let has_text = !file.document.text().is_empty();
            // The host opens a file that no longer exists as a new one.
            let end = if has_text {
                "has changed since the search"
            } else {
                "is empty or no longer exists"
            };
            self.refuse_found(entry, format!("{} {end}", file.name()));
            return Vec::new();
        }
        let typed = self.results_mut().map_or_default(|results| results.take(entry));
        let (mut effects, mut is_blocked) = (Vec::new(), false);
        for Typed { changes, steps, is_blocked: is_own_blocked } in typed {
            let now = self.files[index].document.step();
            let results = self.results();
            let goal = results.and_then(|results| results.step_for(entry, steps, now));
            let mut joins = results.and_then(|results| results.joined(entry, steps[1]));
            if let Some(goal) = goal {
                effects.extend(self.go_to_step(index, goal));
                continue;
            }
            is_blocked |= is_own_blocked;
            if let Some(edit) = changes.first().and_then(|change| change.edits().first())
                && !self.files[index].is_visible()
            {
                // An undo in the file returns to this place.
                let cursor = Selections::new(vec![Selection::cursor(edit.range.start)]);
                self.files[index].document.select(&cursor);
            }
            for change in changes {
                effects.extend(self.change(index, &change, joins));
                joins = Some(self.files[index].document.step());
            }
            let file_steps = [now, self.files[index].document.step()];
            if let Some(results) = self.results_mut() {
                results.link(entry, steps[1], file_steps, false);
            }
        }
        self.correct(index);
        if is_blocked {
            let name = self.files[index].name();
            self.message = format!("{name} has changed since that edit. Undo it there");
        }
        effects
    }

    fn open_found(&mut self, path: String) -> Effect {
        let waiting = Waiting::Open(Opening::Found { path: path.clone() });
        self.send(Call::Open { path }, waiting)
    }

    /// Requests the files with waiting changes from a new host.
    pub(super) fn open_waiting(&mut self) -> Vec<Effect> {
        let path = |results: &Results| {
            results.waiting().map(|entry| results.path(entry).to_owned()).collect()
        };
        let paths: Vec<_> = self.results().map_or_default(path);
        paths.into_iter().map(|path| self.open_found(path)).collect()
    }

    /// Moves a file to another undo step, one step at a time, so that the results can follow.
    fn go_to_step(&mut self, index: usize, goal: usize) -> Vec<Effect> {
        let mut effects = Vec::new();
        while let Some(next) = self.files[index].document.step_towards(goal) {
            let changes = self.files[index].document.follow_to(next);
            effects.extend(self.changed_in(index, changes));
        }
        effects
    }

    /// Returns the results to the lines of a file after a change that came from them.
    fn correct(&mut self, index: usize) {
        let held = self.results_mut().map_or_default(Results::release);
        let Some((entry, own)) = self.files[index].found.zip(self.results_index()) else { return };
        let Some(results) = &mut self.files[own].results else { return };
        let change = results.gather(entry, held, true).map_or_default(|own| own.change);
        self.correct_results(own, entry, &change);
    }

    /// Corrects the results for a file, as a part of the last step there if possible.
    fn correct_results(&mut self, own: usize, entry: usize, change: &Change) {
        let Some(step) = self.results().map(Results::step) else { return };
        self.change_results(own, |editor| {
            if !change.is_empty() {
                drop(editor.change(own, change, Some(step)));
            }
        });
        if let Some(results) = self.results_mut() {
            results.note_correction(entry, step);
        }
    }

    /// Shows the saved text of a file in the results, because the file closes without its later changes.
    pub(super) fn show_saved(&mut self, index: usize) {
        let Some(saved) = self.files[index].document.saved() else { return };
        while self.files[index].found.is_some()
            && let Some(next) = self.files[index].document.step_towards(saved)
        {
            let changes = self.files[index].document.follow_to(next);
            self.follow_file(index, &changes);
        }
    }

    /// Takes back the changes for a file, which cannot get them.
    fn refuse_found(&mut self, entry: usize, message: String) {
        let Some(own) = self.results_index() else { return };
        let Some(results) = &mut self.files[own].results else { return };
        let change = results.refuse(entry);
        self.correct_results(own, entry, &change);
        if message.is_empty() {
            return;
        }
        if self.unchanged.entries.is_empty() {
            self.unchanged.reason = message;
        }
        self.unchanged.entries.insert(entry);
        self.message = self.unchanged.message();
        self.note_refused_save();
    }

    /// Takes back all changes whose files are not open yet, because their host has ended.
    pub(super) fn refuse_waiting(&mut self, reason: &str) {
        let waiting: Vec<_> = self.results().map_or_default(|results| results.waiting().collect());
        for entry in waiting {
            self.refuse_found(entry, reason.to_owned());
        }
    }

    /// Handles the file that the host has opened for a change of the results. `added` is its ID if it was
    /// not open before. Such a file closes again if it refuses the change.
    pub(super) fn found_opened(&mut self, path: &str, added: Option<FileId>) -> Vec<Effect> {
        let entry = self.waiting_entry(path);
        let mut effects = entry.map_or_default(|entry| self.write_opened(entry, path));
        let is_unused =
            |file: &File| file.found.is_none() && !file.is_visible() && !file.is_unsaved();
        let index = added.and_then(|file| self.index(file));
        if index.is_some_and(|index| is_unused(&self.files[index])) {
            effects.extend(self.close(added));
        }
        effects
    }

    fn write_opened(&mut self, entry: usize, path: &str) -> Vec<Effect> {
        if self.with_path(path).is_some() {
            return self.write_found(entry);
        }
        self.refuse_found(entry, format!("{path} has moved since the search"));
        Vec::new()
    }

    /// Handles a file that the host could not open for a change of the results.
    pub(super) fn found_missed(&mut self, path: &str, problem: Option<&Problem>) {
        if let Some(entry) = self.waiting_entry(path) {
            let reason = problem.map_or_else(|| format!("{path} is not a file"), explain);
            self.refuse_found(entry, reason);
        }
    }

    fn waiting_entry(&self, path: &str) -> Option<usize> {
        self.results()?.find(path).filter(|entry| self.is_waiting_for(*entry))
    }

    /// Brings the changes of a file to the results.
    pub(super) fn follow_file(&mut self, index: usize, changes: &[Change]) {
        let file = &self.files[index];
        let Some((entry, own)) = file.found.zip(self.results_index()) else { return };
        let (text, step) = (file.document.text().clone(), file.document.step());
        let seen = Seen { changes: changes.to_vec(), text, step };
        let Some(results) = &mut self.files[own].results else { return };
        if results.hold(&seen) {
            return;
        }
        let Some(gathered) = results.gather(entry, vec![seen], false) else {
            // The file can lose an empty line.
            let lock = results.lock();
            return self.files[own].document.set_lock(lock);
        };
        let Gathered { change, goes_to, is_undone, joins, steps, has_cut } = gathered;
        if let Some(goal) = goes_to {
            self.change_results(own, |editor| {
                let changes = editor.files[own].document.follow_to(goal);
                drop(editor.changed_in(own, changes));
            });
            let rest = self.results().map_or_default(|results| results.whole_difference(entry));
            self.correct_results(own, entry, &rest);
            return;
        }
        self.change_results(own, |editor| drop(editor.change(own, &change, joins)));
        if let Some(results) = self.results_mut() {
            results.link(entry, results.step(), steps, has_cut);
            if is_undone {
                results.note_undone();
            }
        }
    }

    /// Changes the results for a file, so that the change does not go back to it.
    fn change_results(&mut self, index: usize, change: impl FnOnce(&mut Self)) {
        let follow = |editor: &mut Self, is_following| {
            if let Some(results) = &mut editor.files[index].results {
                results.is_following = is_following;
            }
        };
        self.files[index].document.set_lock(Lock::Open);
        follow(self, true);
        change(self);
        follow(self, false);
        if let Some(lock) = self.results().map(Results::lock) {
            self.files[index].document.set_lock(lock);
        }
    }

    /// Shows why the results do not accept an edit at the cursors.
    pub(super) fn tell_refused(&mut self) {
        let file = self.file_mut();
        if !file.document.take_refusal() || !self.message.is_empty() {
            return;
        }
        let file = self.file();
        let Some(results) = &file.results else { return };
        let is_gone = |own: Selection| matches!(results.place_of(own.head), Some((_, None)));
        self.message = if file.document.selections().iter().any(is_gone) {
            GONE.into()
        } else {
            "Paths and line ends cannot be changed in *search*".into()
        };
    }

    /// Undoes or redoes a step of the results.
    pub(super) fn undo_in_results(&mut self, is_undo: bool) -> Vec<Change> {
        let results = self.file().results.as_deref();
        let step = results.and_then(|own| if is_undo { own.undo_step() } else { own.redo_step() });
        step.map_or_default(|step| self.file_mut().document.go_to(step))
    }

    /// Opens the file of the line at the cursor in the results, in the last used pane beside them.
    pub(super) fn go_to_found(&mut self) -> Vec<Effect> {
        let cursor = self.file().cursor();
        let Some(results) = self.file().results.as_deref() else { return Vec::new() };
        let Some((entry, position)) = results.place_of(cursor) else { return Vec::new() };
        let Some(position) = position else {
            self.message = GONE.into();
            return Vec::new();
        };
        let path = results.path(entry).to_owned();
        let last = |pane: &PaneId| self.file_in(*pane).map(|index| self.files[index].shown);
        if let Some(pane) = self.panes.others().max_by_key(last) {
            self.focus_pane(pane);
        }
        let Some(index) = self.with_path(&path) else {
            return vec![
                self.send(Call::Open { path }, Waiting::Open(Opening::Match { position })),
            ];
        };
        self.go_to_match_in(index, position);
        Vec::new()
    }

    /// Jumps to a position that the results have for a file.
    pub(super) fn go_to_match_in(&mut self, index: usize, position: usize) {
        if self.prompt.is_some() {
            return;
        }
        let file = &self.files[index];
        let text = file.document.text();
        // The file can have changed since the search.
        let place = text.place(position.min(text.len()));
        let place = if file.found.is_some() { place } else { Place { column: 0, ..place } };
        self.go_to_place(index, place);
    }
}
