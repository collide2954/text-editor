use text_editor_protocol::{Answer, Call, FileId, Problem};
use text_editor_text::Text;

use super::prompts::{Prompt, Purpose};
use super::questions::Blocked;
use super::{Editor, Effect, Waiting, explain};
use crate::diff::smallest;
use crate::file::{File, Meeting, OnDisk, Saving};

/// The progress of a `save-all` command.
#[derive(Debug, Default)]
pub struct Together {
    waiting: Vec<FileId>,
    all: usize,
    saved: usize,
    problem: String,
}

/// The files that a save writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Meant {
    /// The files with matches of the search in the project.
    Found,
    All,
}

/// A save that waits until the host has opened the files with the last changes in the results.
#[derive(Debug)]
pub struct LateSave {
    meant: Meant,
    /// The number of files that did not get their changes, and the message about them.
    lost: usize,
    problem: String,
}

impl Together {
    /// Whether the message about this file comes with that about the others.
    fn counts(&self, id: FileId) -> bool {
        self.all > 1 && self.waiting.contains(&id)
    }

    /// Returns the files that are not saved yet.
    pub(super) fn files(&mut self) -> impl Iterator<Item = &mut FileId> {
        self.waiting.iter_mut()
    }
}

impl Editor {
    /// Sets whether the language server formats a file before each save.
    pub const fn set_formats(&mut self, formats: bool) {
        self.formats = formats;
    }

    pub(super) fn save_all(&mut self) -> Vec<Effect> {
        self.save_each(Meant::All)
    }

    /// Saves the files with a change in the results of a search in the project.
    pub(super) fn save_found(&mut self) -> Vec<Effect> {
        self.save_each(Meant::Found)
    }

    fn save_each(&mut self, meant: Meant) -> Vec<Effect> {
        if self.has_waiting_changes() {
            let earlier = self.late_save.take();
            let meant = earlier.map_or(meant, |earlier| earlier.meant.max(meant));
            self.late_save = Some(LateSave { meant, lost: 0, problem: String::new() });
            self.message = "Saving after all files are open".into();
            return Vec::new();
        }
        self.save_now(meant, 0, String::new())
    }

    pub(super) fn has_waiting_changes(&self) -> bool {
        self.results().is_some_and(|results| results.waiting().next().is_some())
    }

    /// Notes that a file did not get its changes before the save.
    pub(super) fn note_refused_save(&mut self) {
        let problem = self.unchanged.message();
        if let Some(late) = &mut self.late_save {
            late.lost += 1;
            late.problem = problem;
        }
    }

    /// Saves the files as soon as they all have their changes.
    pub(super) fn save_late(&mut self) -> Vec<Effect> {
        if self.late_save.is_none() || self.has_waiting_changes() {
            return Vec::new();
        }
        let late = self.late_save.take();
        late.map_or_default(|late| self.save_now(late.meant, late.lost, late.problem))
    }

    /// Saves the files. `lost` is the number of the files that did not get their changes.
    fn save_now(&mut self, meant: Meant, lost: usize, lost_problem: String) -> Vec<Effect> {
        let is_meant = |file: &File| meant == Meant::All || file.found.is_some();
        let meant = || self.files.iter().filter(|file| is_meant(file));
        // A deleted file can be missing for a reason, so only a save of its own creates it again.
        let files: Vec<_> =
            meant().filter(|file| file.is_modified() && !file.is_deleted()).collect();
        let is_other = |file: &&File| {
            file.is_deleted() || file.is_unsaved() && (file.id().is_none() || !file.is_modified())
        };
        let problem = |file: &File| {
            if file.is_deleted() { file.deleted() } else { file.not_saved() }
        };
        let problem = meant().find(is_other).map(problem);
        let others = lost + usize::from(problem.is_some());
        let problem = problem.unwrap_or(lost_problem);
        // A file that changed on disk is not counted, because it has its own prompt.
        let waiting = files.iter().filter(|file| !file.is_changed_on_disk());
        let waiting: Vec<_> = waiting.filter_map(|file| file.id()).collect();
        let files: Vec<_> = files.into_iter().filter_map(File::id).collect();
        let all = waiting.len() + others;
        if files.is_empty() {
            let message = if problem.is_empty() { "Every file is saved" } else { &problem };
            message.clone_into(&mut self.message);
        }
        if waiting.len() > 1 {
            self.message = format!("Saving {} files", waiting.len());
        }
        self.together = Together { all, waiting, saved: 0, problem };
        files.into_iter().flat_map(|file| self.save(file)).collect()
    }

    /// Saves the current file, or opens the prompt for the path of a new one.
    pub(super) fn save_current(&mut self) -> Vec<Effect> {
        match self.file().id() {
            Some(file) => self.save(file),
            None if self.in_results() => self.save_found(),
            None => self.ask_for_path(),
        }
    }

    /// Saves a file. If the last save failed because another program had changed the file, a prompt
    /// opens before the file is overwritten. A second save waits for the first one.
    pub(super) fn save(&mut self, id: FileId) -> Vec<Effect> {
        let Some(index) = self.index(id) else { return Vec::new() };
        if self.is_lost(id) {
            return self.save_on_new_host(id);
        }
        let formats = self.formats;
        if self.files[index].is_changed_on_disk() {
            self.ask_to_overwrite(index, id);
            return Vec::new();
        }
        let file = &mut self.files[index];
        match &mut file.saving {
            Some(Saving::Formatting | Saving::Reopening) => return Vec::new(),
            Some(Saving::Writing { again, .. }) => {
                *again = true;
                return Vec::new();
            }
            None if !formats => return self.write(id, false),
            None => file.saving = Some(Saving::Formatting),
        }
        self.ask_for_form(index, id, true, None)
    }

    fn ask_to_overwrite(&mut self, index: usize, id: FileId) {
        let is_same =
            |prompt: &Prompt| matches!(prompt.purpose, Purpose::Overwrite { file } if file == id);
        if !self.prompt.iter().chain(&self.questions).any(is_same) {
            let name = self.files[index].name();
            let label = format!("{name} changed on disk. Overwrite it? (y/n) ");
            let purpose = Purpose::Overwrite { file: id };
            self.questions.push_back(Prompt::new(label, String::new(), purpose));
        }
        self.ask_next();
    }

    fn ask_for_form(
        &mut self,
        index: usize,
        id: FileId,
        imports: bool,
        step: Option<usize>,
    ) -> Vec<Effect> {
        let file = &self.files[index];
        let (revision, text) = (file.revision, file.document.text().clone());
        let limit = Effect::Limit(self.next_call);
        let waiting = Waiting::Format { file: id, revision, text, step };
        vec![self.send(Call::Format { file: id, imports }, waiting), limit]
    }

    /// Saves a file and then closes it, unless it was edited during the save.
    pub(super) fn save_and_close(&mut self, id: FileId) -> Vec<Effect> {
        if let Some(index) = self.index(id) {
            self.files[index].closes = true;
        }
        self.save(id)
    }

    /// Handles the timeout of a call. A file that waits for the formatter is saved without
    /// formatting, and an editor that waits for the program in the terminal quits.
    pub fn give_up(&mut self, call: u64) -> Vec<Effect> {
        match self.waiting.remove(&call) {
            Some(Waiting::LastProgram) => {
                self.waiting.insert(call, Waiting::GivenUp);
                self.receive_last_program(Ok(Answer::Program(None)))
            }
            Some(Waiting::Format { file, .. }) => {
                self.waiting.insert(call, Waiting::GivenUp);
                self.write(file, false)
            }
            Some(other) => {
                self.waiting.insert(call, other);
                Vec::new()
            }
            None => Vec::new(),
        }
    }

    /// Applies the formatting, unless an edit since the request conflicts with it, and then saves
    /// the file in any case. After a correction of the imports, this first requests the formatting
    /// of the new version.
    pub(super) fn receive_format(
        &mut self,
        id: FileId,
        revision: u64,
        text: &Text,
        step: Option<usize>,
        result: Result<Answer, Problem>,
    ) -> Vec<Effect> {
        let Some(index) = self.index(id) else { return Vec::new() };
        let has_imports = matches!(result, Ok(Answer::Imports(_)));
        let mut effects = Vec::new();
        if let Ok(Answer::Change(change) | Answer::Imports(change)) = result
            && let Some(change) = smallest(&change, text, self.files[index].cursor())
            && let Some(change) = self.files[index].today(&change, revision, Meeting::Apart)
        {
            effects = self.change(index, &change, step);
        }
        if has_imports {
            // One undo step contains both the imports and the formatting.
            let step = (!effects.is_empty()).then(|| self.files[index].document.step());
            effects.extend(self.ask_for_form(index, id, false, step));
        } else {
            effects.extend(self.write(id, false));
        }
        effects
    }

    pub(super) fn write(&mut self, id: FileId, overwrite: bool) -> Vec<Effect> {
        let Some(index) = self.index(id) else { return Vec::new() };
        if overwrite {
            // The user prefers this text to the one on the disk.
            self.stop_reload(id);
            self.files[index].on_disk = OnDisk::Same;
        }
        if self.is_lost(id) {
            return self.save_on_new_host(id);
        }
        let file = &mut self.files[index];
        let step = file.document.seal_step();
        file.saving = Some(Saving::Writing { step, again: false });
        let waiting = Waiting::Save { file: id, step };
        vec![self.send(Call::Save { file: id, overwrite }, waiting)]
    }

    pub(super) fn receive_save(
        &mut self,
        id: FileId,
        step: usize,
        result: Result<Answer, Problem>,
    ) -> Vec<Effect> {
        // The whole text is already on its way to the host, so another save works.
        if matches!(result, Err(Problem::OutOfSync { .. })) {
            return self.write(id, false);
        }
        let is_saved = result.is_ok();
        let Some(index) = self.index(id) else {
            if let Err(problem) = result {
                self.message = explain(&problem);
            }
            self.count(id, is_saved);
            return Vec::new();
        };
        let file = &mut self.files[index];
        let again = matches!(file.saving.take(), Some(Saving::Writing { again: true, .. }));
        file.closes &= is_saved;
        match result {
            Ok(_) => {
                file.document.set_saved(Some(step));
                if file.is_deleted() {
                    file.on_disk = OnDisk::Same;
                }
                // The disk can have space again.
                file.not_stored = None;
                if again && file.is_modified() {
                    return self.save(id);
                }
                if !self.together.counts(id) {
                    self.message = format!("Saved {}", file.path());
                }
                if std::mem::take(&mut file.closes) && !file.is_modified() {
                    self.count(id, is_saved);
                    return self.close(Some(id));
                }
                // The host reported this change just before or after it wrote the file.
                if file.is_changed_on_disk() && !file.is_modified() {
                    self.count(id, is_saved);
                    return self.follow_disk(index);
                }
            }
            Err(Problem::ChangedOnDisk) if !file.is_modified() => {
                self.count(id, is_saved);
                return self.follow_disk(index);
            }
            Err(Problem::ChangedOnDisk) => {
                // A prompt would capture the keys that the user is typing.
                file.on_disk = OnDisk::Changed;
                self.message =
                    format!("{} changed on disk. Save it again to overwrite it", file.name());
                self.together.problem.clone_from(&self.message);
            }
            Err(problem) => {
                self.message = explain(&problem);
                self.together.problem.clone_from(&self.message);
            }
        }
        self.count(id, is_saved);
        Vec::new()
    }

    /// Whether the file on the disk has the current text, which an action needs. During a save, this
    /// keeps the action until the save ends.
    pub(super) fn is_saved_for(&mut self, action: Blocked) -> bool {
        if !self.is_modified() {
            return true;
        }
        let file = self.file();
        if let Some(id) = file.id().filter(|_| file.is_being_saved()) {
            self.after_save = Some((id, action));
            self.message = format!("Saving {} first", self.name());
        } else {
            self.message = format!("Save {} first", self.name());
        }
        false
    }

    /// Runs the action that waited for the end of a save. After a failed save, the error stays
    /// visible instead.
    pub(super) fn run_after_save(&mut self, id: FileId, is_saved: bool) -> Vec<Effect> {
        let index = self.index(id);
        if index.is_some_and(|index| self.files[index].saving.is_some()) {
            return Vec::new();
        }
        let effects = self.step_after_save(id, is_saved);
        if !effects.is_empty() {
            return effects;
        }
        let action = self.after_save.take_if(|(file, _)| *file == id);
        let (Some((_, action)), Some(index), true) = (action, index, is_saved) else {
            return Vec::new();
        };
        if index != self.current && !matches!(action, Blocked::Stage { .. }) {
            let name = self.files[index].name();
            self.message = format!("The command for {name} did not run, because you left the file");
            return Vec::new();
        }
        self.perform(action)
    }

    /// Quits, but first writes the files whose save still waits for the formatter or for another
    /// save.
    pub(super) fn quit(&mut self) -> Vec<Effect> {
        let files = self.files.iter().filter(|file| file.waits_to_be_written());
        let files: Vec<_> = files.filter_map(File::id).collect();
        if files.is_empty() {
            self.end_journals();
            return vec![Effect::Quit];
        }
        self.message = "Saving files before quitting".into();
        let mut effects = Vec::new();
        for file in files {
            self.last_saves.push(self.next_call);
            effects.extend(self.write(file, false));
        }
        effects
    }

    /// Quits after the last call in `last_saves` has finished. A failed save keeps the editor open.
    pub(super) fn quit_after(&mut self, call: u64, is_saved: bool) -> Option<Effect> {
        let place = self.last_saves.iter().position(|save| *save == call)?;
        self.last_saves.swap_remove(place);
        if !is_saved {
            self.last_saves.clear();
        }
        if !is_saved || !self.last_saves.is_empty() {
            return None;
        }
        self.end_journals();
        Some(Effect::Quit)
    }

    /// Counts a finished save of `save-all`, and after the last one shows the number of saved
    /// files.
    pub(super) fn count(&mut self, id: FileId, is_saved: bool) {
        let together = &mut self.together;
        let Some(place) = together.waiting.iter().position(|file| *file == id) else { return };
        together.waiting.swap_remove(place);
        together.saved += usize::from(is_saved);
        let Together { all, saved, .. } = *together;
        if !together.waiting.is_empty() || all < 2 {
            return;
        }
        self.message = if saved == all {
            format!("Saved {all} files")
        } else {
            format!("Saved {saved} of {all} files. {}", together.problem).trim_end().to_owned()
        };
    }
}
