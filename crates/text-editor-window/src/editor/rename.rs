use text_editor_protocol::{Answer, Call, FileChange, Problem};
use text_editor_text::{Change, Side};

use super::prompts::{Prompt, Purpose};
use super::{Editor, Effect, Here, Opening, Revisions, Waiting, explain};
use crate::file::Meeting;

/// The progress of a rename across files.
#[derive(Debug, Default)]
pub struct Renaming {
    files: usize,
    /// The number of `files` that already had unsaved changes.
    unsaved: usize,
    /// The number of files that the host has yet to open.
    opening: usize,
    missed: Vec<String>,
}

impl Editor {
    pub(super) fn ask_for_name(&mut self) {
        let file = self.file();
        let (Some(here), Some(range)) = (self.here(), file.name_at(file.cursor())) else {
            self.message = "The cursor is not on a name".into();
            return;
        };
        let old = file.document.text().slice(range);
        let (label, input) = (format!("Rename {old} to: "), old.clone());
        self.prompt = Some(Prompt::new(label, input, Purpose::Rename { here, old }));
    }

    pub(super) fn rename(&mut self, here: Here, old: String, new: String) -> Vec<Effect> {
        let Some(index) = self.index(here.file).filter(|_| new != old) else { return Vec::new() };
        let position = self.files[index].moved(here.position, here.revision, Side::After);
        let Some(position) = position else { return Vec::new() };
        let call = Call::Rename { file: here.file, position, name: new };
        let waiting = Waiting::Changes { old, revisions: self.revisions() };
        vec![self.send(call, waiting)]
    }

    pub(super) fn receive_changes(
        &mut self,
        old: &str,
        revisions: &Revisions,
        result: Result<Answer, Problem>,
    ) -> Vec<Effect> {
        let changes = match result {
            Ok(Answer::Changes(changes)) => changes,
            Ok(_) => Vec::new(),
            Err(problem) => {
                self.message = explain(&problem);
                return Vec::new();
            }
        };
        let mut effects = Vec::new();
        for FileChange { path, change } in changes {
            if let Some(index) = self.with_path(&path) {
                let revision = self.revision_of(index, revisions);
                effects.extend(self.put_name(index, &change, revision, old));
            } else {
                self.renaming.opening += 1;
                let opening = Opening::Rename { path: path.clone(), change, old: old.into() };
                effects.push(self.send(Call::Open { path }, Waiting::Open(opening)));
            }
        }
        self.tell_names();
        effects
    }

    /// Applies a rename to a file that was opened for it.
    pub(super) fn name_opened(&mut self, index: usize, change: &Change, old: &str) -> Vec<Effect> {
        self.renaming.opening = self.renaming.opening.saturating_sub(1);
        let effects = self.put_name(index, change, 0, old);
        self.tell_names();
        effects
    }

    pub(super) fn name_missed(&mut self, path: &str) {
        self.renaming.opening = self.renaming.opening.saturating_sub(1);
        self.renaming.missed.push(path.rsplit(['/', '\\']).next().unwrap_or(path).to_owned());
        self.tell_names();
    }

    /// Applies a rename to a file, if the old name is still at each position.
    fn put_name(&mut self, index: usize, change: &Change, revision: u64, old: &str) -> Vec<Effect> {
        let file = &self.files[index];
        let text = file.document.text();
        let change = file.today(change, revision, Meeting::Apart).filter(|change| {
            let mut ranges = change.edits().iter().map(|edit| edit.range.clone());
            ranges.all(|range| range.is_empty() || text.slice(range).contains(old))
        });
        let Some(change) = change else {
            self.renaming.missed.push(file.name().to_owned());
            return Vec::new();
        };
        self.renaming.files += 1;
        self.renaming.unsaved += usize::from(file.is_modified());
        self.change(index, &change, None)
    }

    /// Shows the result of a rename after the host has opened every file.
    fn tell_names(&mut self) {
        if self.renaming.opening > 0 {
            return;
        }
        let Renaming { files, unsaved, missed, .. } = std::mem::take(&mut self.renaming);
        let done = match files {
            0 => "Nothing was renamed".into(),
            1 => "Renamed in 1 file".into(),
            _ => format!("Renamed in {files} files"),
        };
        let before = match unsaved {
            0 => String::new(),
            _ => format!(", {unsaved} with earlier unsaved changes"),
        };
        let but = match missed.as_slice() {
            [] => String::new(),
            _ => format!(". Could not change {}", missed.join(", ")),
        };
        self.message = done + &before + &but;
    }
}
