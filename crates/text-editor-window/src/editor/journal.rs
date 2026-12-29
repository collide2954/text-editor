//! The journal of the open buffers, and the unsaved text of windows that have ended.

use text_editor_protocol::{Call, FileId};
use text_editor_text::Document;

use super::last_session::Restoring;
use super::{Editor, Effect, Waiting};
use crate::file::{File, Saving};
use crate::journal::{JournalJob, JournalNews, Owner};
use crate::question::{Question, list};

/// The part of the editor that belongs to the journal.
#[derive(Debug, Default)]
pub struct Journaling {
    /// The document from the journal for the file that opens with the next response of the host.
    document: Option<(String, Box<Document>)>,
    /// The jobs for closed buffers.
    jobs: Vec<JournalJob>,
    /// The names of the files whose unsaved text is back since the last key.
    recovered: Vec<String>,
    /// Whether the user has run `recover-files` and waits for the result.
    recovers: bool,
    /// The last reason why the journal could not store a change.
    problem: Option<String>,
    /// Whether the editor quits, so that further changes do not count.
    has_ended: bool,
    /// The hash of the files and the panes in the stored session, or `None` before the first file.
    pub shape: Option<u64>,
    /// Whether the session is stored again, although only its cursors can have changed.
    pub is_due: bool,
    /// The last session while its files open.
    pub restoring: Option<Box<Restoring>>,
}

impl Journaling {
    pub fn forget_names(&mut self) {
        self.recovered.clear();
    }
}

impl Editor {
    /// Returns the jobs for the journal after a key or any other event.
    pub fn journal(&mut self) -> Vec<Effect> {
        let mut jobs = std::mem::take(&mut self.journaling.jobs);
        if !self.journaling.has_ended {
            for file in &mut self.files {
                note(file, &mut jobs);
            }
            jobs.extend(self.note_session());
        }
        jobs.into_iter().map(Effect::Journal).collect()
    }

    /// Ends the journal of a closed buffer. Its unsaved changes are discarded, and a redo in the next
    /// window brings them back.
    pub(super) fn end_journal(&mut self, mut file: File) {
        end(&mut file, false, &mut self.journaling.jobs);
    }

    /// Ends the journals of all buffers. Without a host, the files cannot be saved, so the next window
    /// offers their unsaved text.
    pub(super) fn end_journals(&mut self) {
        self.journaling.has_ended = true;
        self.journaling.is_due = true;
        let session = self.note_session();
        self.journaling.jobs.extend(session);
        let keeps = self.ended.is_some();
        for file in &mut self.files {
            end(file, keeps, &mut self.journaling.jobs);
        }
    }

    pub fn hear_journal(&mut self, news: JournalNews) -> Vec<Effect> {
        match news {
            JournalNews::Opened(path, document) => {
                self.journaling.document = Some((path, document));
            }
            JournalNews::Unsaved(owners) => return self.receive_unsaved(owners),
            JournalNews::Scratch(document) => self.receive_scratch(*document),
            JournalNews::Session(session) => return self.receive_session(session),
            JournalNews::Failed(owner, reason) => {
                let file = self.files.iter_mut().find(|file| file.journal.as_ref() == Some(&owner));
                if let Some(file) = file {
                    file.document.stop_entries();
                    file.not_stored = Some(file.revision);
                }
                if self.journaling.problem.as_ref() != Some(&reason) {
                    self.message = format!(
                        "The journal could not store the changes, so a crash would lose them: {reason}"
                    );
                    self.journaling.problem = Some(reason);
                }
            }
        }
        Vec::new()
    }

    /// Continues with the undo steps and the unsaved text of an earlier window in a file that has just
    /// opened.
    pub(super) fn restore(&mut self, id: FileId, index: usize) -> Option<Effect> {
        let file = &mut self.files[index];
        let document = self.journaling.document.take();
        let (_, document) = document.filter(|(path, _)| path == file.path())?;
        let change = file.restore(*document);
        if !file.is_modified() {
            return None;
        }
        let changed = if file.is_changed_on_disk() {
            ". The file also changed on disk, so saving asks before it overwrites it"
        } else {
            ". M-x revert-file discards them"
        };
        let owner = Owner::File(file.path().to_owned());
        self.journaling.recovered.push(file.name().to_owned());
        let names = &self.journaling.recovered;
        let more = if names.len() == 1 { changed } else { "" };
        self.message = format!("Recovered the unsaved changes of {}{more}", list(names, "and"));
        self.answer_for(&owner);
        Some(self.send(Call::Edit { file: id, change }, Waiting::Nothing))
    }

    /// Reports that a file does not exist any more, and also that its text is from the journal.
    pub(super) fn tell_deleted(&mut self, index: usize) {
        let file = &self.files[index];
        self.message = match &self.journaling.recovered[..] {
            [name] if name == file.name() => format!(
                "Recovered the unsaved changes of {name}. The file was deleted on disk, and C-x C-s \
                 creates it again"
            ),
            names if names.iter().any(|name| name == file.name()) => return,
            _ => file.deleted(),
        };
    }

    /// Removes a buffer from the question about unsaved text.
    fn answer_for(&mut self, owner: &Owner) {
        self.asking.retain_mut(|question| {
            if let Question::Recover { owners } = question {
                owners.retain(|other| other != owner);
                return !owners.is_empty();
            }
            true
        });
    }

    pub(super) fn look_for_unsaved(&mut self) -> Vec<Effect> {
        self.journaling.recovers = true;
        vec![Effect::Journal(JournalJob::Look)]
    }

    fn receive_unsaved(&mut self, mut owners: Vec<Owner>) -> Vec<Effect> {
        self.asking.retain(|question| !matches!(question, Question::Recover { .. }));
        // A file can have opened in the meantime.
        let is_open =
            |owner: &Owner| self.files.iter().any(|file| file.owner().as_ref() == Some(owner));
        owners.retain(|owner| *owner == Owner::Scratch || !is_open(owner));
        let recovers = std::mem::take(&mut self.journaling.recovers);
        if recovers {
            if owners.is_empty() {
                self.message = "No earlier session has left unsaved changes".into();
            }
            return self.recover(owners);
        }
        if !owners.is_empty() {
            self.raise(Question::Recover { owners });
        }
        Vec::new()
    }

    /// Opens the buffers with the unsaved text of an earlier window.
    pub(super) fn recover(&mut self, owners: Vec<Owner>) -> Vec<Effect> {
        let mut effects = Vec::new();
        for owner in owners {
            match owner {
                Owner::File(path) => effects.extend(self.open(&path)),
                Owner::Scratch
                    if self.files.iter().any(|file| file.is_scratch() && file.is_modified()) =>
                {
                    self.message =
                        "Save *scratch* first, and run recover-files again for the earlier one"
                            .into();
                }
                Owner::Scratch => effects.push(Effect::Journal(JournalJob::OpenScratch)),
            }
        }
        effects
    }

    fn receive_scratch(&mut self, document: Document) {
        let index = self.files.iter().position(File::is_scratch).unwrap_or_else(|| {
            self.files.push(File::default());
            self.files.len() - 1
        });
        self.files[index].restore(document);
        self.show(index);
        self.file_mut().follows = true;
        self.journaling.recovered.push("*scratch*".into());
        let names = list(&self.journaling.recovered, "and");
        self.message = format!("Recovered the unsaved changes of {names}");
        self.answer_for(&Owner::Scratch);
    }
}

/// Adds the new undo steps of a buffer to the jobs.
fn note(file: &mut File, jobs: &mut Vec<JournalJob>) {
    if file.not_stored == Some(file.revision) {
        return;
    }
    let old = if file.has_moved() { file.journal.take() } else { None };
    if old.is_some() {
        file.document.stop_entries();
    }
    if file.has_journal()
        && let Some(entries) = file.document.take_entries()
        && let Some(owner) = file.owner()
    {
        (file.journal, file.not_stored) = (Some(owner.clone()), None);
        jobs.push(JournalJob::Write { owner, entries, is_unsaved: !file.document.is_saved() });
    }
    jobs.extend(old.map(|owner| JournalJob::Close { owner, is_kept: false }));
}

/// Adds the last jobs for a buffer. With `keeps`, its unsaved text stays unsaved in the journal.
/// Otherwise the journal ends at the saved text, and a redo brings the unsaved changes back.
fn end(file: &mut File, keeps: bool, jobs: &mut Vec<JournalJob>) {
    let mut document = file.document.clone();
    if let Some(Saving::Writing { step, .. }) = file.saving {
        document.set_saved(Some(step));
    }
    if !keeps && let Some(step) = document.saved() {
        document.go_to(step);
    }
    let is_saved = document.is_saved();
    let shown = std::mem::replace(&mut file.document, document);
    note(file, jobs);
    let is_kept = keeps || is_saved && file.not_stored.is_none() && !file.is_scratch();
    file.document = shown;
    jobs.extend(file.journal.take().map(|owner| JournalJob::Close { owner, is_kept }));
}
