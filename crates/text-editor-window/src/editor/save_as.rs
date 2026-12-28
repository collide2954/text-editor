//! Saving a file under another name.

use text_editor_protocol::{Answer, Call, FileId, Folder, Problem};

use super::prompts::{Prompt, Purpose};
use super::{Editor, Effect, Waiting, explain};
use crate::file::{File, OnDisk};
use crate::path;

impl Editor {
    /// Opens the prompt for the new path of the current file.
    pub(super) fn ask_for_path(&mut self) -> Vec<Effect> {
        let file = self.file();
        if file.is_listing() || file.results.is_some() {
            self.message = "No file is open".into();
            return Vec::new();
        }
        if file.commit_message().is_some() {
            self.message = "C-c C-c commits with this message".into();
            return Vec::new();
        }
        let purpose = Purpose::SaveAs { file: file.id() };
        self.ask_in_folder("Save as: ", purpose)
    }

    /// Opens a prompt for a path. The input starts with the folder of the current file, or for
    /// `*scratch*` with the current folder of the host.
    pub(super) fn ask_in_folder(&mut self, label: &str, purpose: Purpose) -> Vec<Effect> {
        let folder = self.folder().map(|folder| path::join(folder, ""));
        let is_unknown = folder.is_none();
        self.prompt = Some(Prompt::new(label.into(), folder.unwrap_or_default(), purpose));
        if !is_unknown {
            return self.ask_for_names();
        }
        vec![self.send(Call::List { path: ".".into() }, Waiting::CurrentFolder)]
    }

    /// Writes the current folder into the prompt, unless the user has typed a path in the meantime.
    pub(super) fn receive_current_folder(&mut self, folder: Folder) {
        if let Some(prompt) = &mut self.prompt
            && matches!(
                prompt.purpose,
                Purpose::SaveAs { file: None }
                    | Purpose::OpenFile
                    | Purpose::ListFolder
                    | Purpose::TrustFolder
                    | Purpose::LoadPlugin
            )
            && prompt.input.is_empty()
        {
            prompt.start_in(folder);
        }
    }

    /// Writes the document to another path. The next prompt opens before the response, so that a
    /// `y` that was typed before the question does not overwrite a file.
    pub(super) fn save_as(
        &mut self,
        file: Option<FileId>,
        path: String,
        overwrite: bool,
    ) -> Vec<Effect> {
        let Some(index) = self.buffer_of(file) else { return Vec::new() };
        let mut effects = if self.ended.is_some() { self.start_host() } else { Vec::new() };
        if file.is_some_and(|file| self.is_lost(file)) {
            let name = self.files[index].name();
            self.message = format!("A new host is opening {name}. Save it again");
            return effects;
        }
        let open = &mut self.files[index];
        let step = open.document.seal_step();
        let (revision, text) = (open.revision, open.document.text().to_string());
        self.ask(String::new(), Purpose::OverwriteOther { file, path: None });
        let waiting = Waiting::SaveAs { file, path: path.clone(), revision, step };
        effects.push(self.send(Call::SaveAs { file, path, text, overwrite }, waiting));
        effects
    }

    /// Saves under the path from the prompt, which can be relative to the folder of the file.
    pub(super) fn save_as_typed(&mut self, file: Option<FileId>, typed: &str) -> Vec<Effect> {
        let index = self.buffer_of(file);
        let folder = index.and_then(|index| path::folder(self.files[index].path()));
        let path = path::from_prompt(folder, typed);
        self.save_as(file, path, false)
    }

    /// Returns the index of a file, or of `*scratch*` without an ID.
    fn buffer_of(&self, file: Option<FileId>) -> Option<usize> {
        file.map_or_else(|| self.files.iter().position(File::is_scratch), |file| self.index(file))
    }

    pub(super) fn receive_save_as(
        &mut self,
        file: Option<FileId>,
        path: String,
        (revision, step): (u64, usize),
        result: Result<Answer, Problem>,
    ) -> Vec<Effect> {
        let waits = Purpose::OverwriteOther { file, path: None };
        let is_waiting = self.prompt.as_ref().is_some_and(|prompt| prompt.purpose == waits);
        if is_waiting {
            self.prompt = None;
        }
        // `*scratch*` can have been closed in the meantime, and a new one starts at revision 0.
        let index = self.buffer_of(file).filter(|&index| self.files[index].revision >= revision);
        let mut effects = Vec::new();
        match result {
            Ok(Answer::Opened { file: new, path, text }) => {
                self.message = format!("Saved {path}");
                effects = self.move_buffer(index, new, path, &text);
            }
            Ok(_) => {
                if let Some(index) = index {
                    let file = &mut self.files[index];
                    file.document.set_saved(Some(step));
                    file.on_disk = OnDisk::Same;
                    self.message = format!("Saved {}", file.path());
                }
            }
            Err(Problem::Exists) if is_waiting => {
                let label = format!("{} exists. Overwrite it? (y/n) ", path::name(&path));
                self.ask(label, Purpose::OverwriteOther { file, path: Some(path) });
            }
            // The path is the one of the file itself, which has a newer version on the disk.
            Err(Problem::ChangedOnDisk) => effects = index.map_or_default(|i| self.follow_disk(i)),
            Err(problem) => self.message = explain(&problem),
        }
        effects
    }

    /// Changes a buffer to the file that the host has written for it, and closes the old file on
    /// the host.
    fn move_buffer(
        &mut self,
        index: Option<usize>,
        new: FileId,
        path: String,
        text: &str,
    ) -> Vec<Effect> {
        self.offer(path::name(&path));
        let Some(index) = index else {
            return vec![self.send(Call::Close { file: new }, Waiting::Nothing)];
        };
        let file = &mut self.files[index];
        (file.on_disk, file.closes) = (OnDisk::Same, false);
        // The results of a search have the lines of the old file.
        file.found = None;
        self.move_file(index, new, path, text)
    }
}
