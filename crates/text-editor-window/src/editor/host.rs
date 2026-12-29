//! The end of a host process, and the start of a new one that opens the files again.

use std::time::Duration;

use text_editor_protocol::{Answer, Call, FileId, Problem};

use super::prompts::Purpose;
use super::{Editor, Effect, Opening, Waiting, explain};
use crate::file::{File, OnDisk, Saving};

/// The shortest run of a host after which a new one starts without a key. A host that ends at each
/// start would otherwise do so without a pause.
const STABLE: Duration = Duration::from_secs(10);
/// The number of IDs for one host. The IDs of the next one start after them, so that a late call for a
/// file of the old host never reaches another file.
const NUMBERS: u32 = 1 << 20;

impl Editor {
    /// Handles the end of a host that ran for the time `ran`. If this was long enough, a new one starts
    /// at once, and otherwise with the next save.
    pub fn disconnect(&mut self, reason: &str, ran: Duration) -> Vec<Effect> {
        self.last_saves.clear();
        self.message = format!("{reason}. The next save starts a new one");
        let is_stable = ran >= STABLE;
        // A running save no longer gets a response.
        for file in &mut self.files {
            let is_open = file.saving.take().is_some() && file.is_unsaved();
            if is_open && is_stable {
                file.saving = Some(Saving::Reopening);
            } else if is_open {
                file.closes = false;
                self.message = format!("{reason}, so {}{}", file.not_saved(), file.recovery());
            }
        }
        self.ended = Some(reason.to_owned());
        if !is_stable {
            self.refuse_waiting(reason);
        }
        self.lost.clear();
        self.waiting.retain(|_, waiting| !waiting.is_work() && !waiting.shows_file());
        self.journaling.restoring = None;
        self.drop_keys();
        self.lose_step();
        self.prompt.take_if(|prompt| prompt.purpose.waits());
        self.lose_all_plugins(reason);
        if !is_stable {
            self.stop_searches(reason);
            return Vec::new();
        }
        let has_terminal = self.terminal.is_some();
        let effects = self.start_host();
        let rest = if has_terminal { ". The terminal is closed" } else { "" };
        self.message = format!("{reason}, and a new one starts{rest}");
        effects
    }

    /// Starts a new host if the last one has ended, for a command that needs one.
    pub(super) fn ensure_host(&mut self) -> Vec<Effect> {
        if self.ended.is_some() { self.start_host() } else { Vec::new() }
    }

    /// Starts a new host, which gets the plugins and opens the files again.
    pub(super) fn start_host(&mut self) -> Vec<Effect> {
        self.ended = None;
        self.hosts += 1;
        self.waiting.clear();
        self.servers.clear();
        if self.terminal.is_some() {
            self.close_terminal();
        }
        let first = self.hosts.saturating_mul(NUMBERS);
        let mut effects =
            vec![Effect::StartHost, self.send(Call::NumberFrom { first }, Waiting::Nothing)];
        if let Some(active) = self.plugins.clone() {
            effects.push(self.send(Call::Plugins { active }, Waiting::Plugins));
        }
        // The visible file comes first.
        let visible = self.file().id();
        let others = self.files.iter().filter_map(File::id);
        let others: Vec<_> = others.filter(|file| Some(*file) != visible).collect();
        effects.extend(visible.into_iter().chain(others).filter_map(|file| self.open_again(file)));
        effects.extend(self.open_waiting());
        effects.extend(self.repeat_searches());
        effects
    }

    /// Requests a file from the new host.
    fn open_again(&mut self, old: FileId) -> Option<Effect> {
        let path = self.files[self.index(old)?].path().to_owned();
        self.lost.insert(old);
        Some(self.send(Call::Open { path }, Waiting::Open(Opening::Again { file: old })))
    }

    /// Whether the current host does not have this file yet.
    pub(super) fn is_lost(&self, file: FileId) -> bool {
        self.ended.is_some() || self.lost.contains(&file)
    }

    /// Saves a file as soon as a new host has it.
    pub(super) fn save_on_new_host(&mut self, id: FileId) -> Vec<Effect> {
        let Some(index) = self.index(id) else { return Vec::new() };
        self.files[index].saving = Some(Saving::Reopening);
        self.message = format!("Saving {} on a new host", self.files[index].name());
        if self.ended.is_some() {
            return self.start_host();
        }
        let is_waiting = |waiting: &Waiting| matches!(waiting, Waiting::Open(Opening::Again { file }) if *file == id);
        if self.waiting.values().any(is_waiting) {
            return Vec::new();
        }
        self.open_again(id).into_iter().collect()
    }

    /// Continues with a file that the new host has opened with the content `text`. A buffer without
    /// changes follows the disk, except to an empty text, because the file can be missing.
    pub(super) fn receive_again(
        &mut self,
        old: FileId,
        new: FileId,
        path: String,
        text: &str,
    ) -> Vec<Effect> {
        self.lost.remove(&old);
        let Some(index) = self.index(old) else {
            return vec![self.send(Call::Close { file: new }, Waiting::Nothing)];
        };
        let file = &self.files[index];
        let is_waiting = file.saving == Some(Saving::Reopening);
        let saved = file.document.saved().map(|step| file.document.text_of(step));
        let is_changed = saved.is_none_or(|saved| saved.to_string() != text);
        let follows = is_changed && !file.is_modified() && !text.is_empty();
        if follows {
            let change = file.change_to(text);
            // The new host has this text already.
            drop(self.change(index, &change, None));
            let document = &mut self.files[index].document;
            let step = document.seal_step();
            document.set_saved(Some(step));
        }
        let effects = self.move_file(index, new, path, text);
        // The new host does not have the old file.
        let is_close = |effect: &Effect| matches!(effect, Effect::Send(request) if request.call == Call::Close { file: old });
        let mut effects: Vec<_> = effects.into_iter().filter(|effect| !is_close(effect)).collect();
        if is_changed && !follows {
            self.files[index].on_disk = OnDisk::Changed;
        }
        self.rename_file(old, new);
        if is_waiting {
            effects.extend(self.save(new));
        }
        effects
    }

    /// Reports that the new host could not open a file. The next save tries it again.
    pub(super) fn miss_again(&mut self, id: FileId, result: &Result<Answer, Problem>) {
        let Some(index) = self.index(id) else { return };
        let reason = result.as_ref().map_or_else(explain, |_| "It is a folder now".into());
        let file = &mut self.files[index];
        self.message = if file.saving.take() == Some(Saving::Reopening) {
            file.closes = false;
            format!("{}, because the new host could not open it: {reason}", file.not_saved())
        } else {
            format!("The new host could not open {}: {reason}", file.name())
        };
        self.count(id, false);
    }

    /// Changes the ID of a file in everything that waits for it.
    fn rename_file(&mut self, old: FileId, new: FileId) {
        let prompts = self.prompt.iter_mut().chain(&mut self.questions);
        let asked = prompts.filter_map(|prompt| match &mut prompt.purpose {
            Purpose::Overwrite { file } => Some(file),
            Purpose::SaveAs { file } | Purpose::OverwriteOther { file, .. } => file.as_mut(),
            _ => None,
        });
        let after = self.after_save.as_mut().map(|(file, _)| file);
        for file in asked.chain(after).chain(self.together.files()) {
            if *file == old {
                *file = new;
            }
        }
    }

    /// Marks a file as deleted if the new host did not find it.
    pub(super) fn hear_missing(&mut self, id: FileId) -> bool {
        let Some(index) = self.index(id) else { return false };
        let is_missing = self.files[index].is_changed_on_disk();
        if is_missing {
            self.files[index].on_disk = OnDisk::Deleted;
            self.message = format!("{} was deleted on disk", self.files[index].name());
        }
        is_missing
    }
}
