//! Changes of the open files by other programs, and edits that the host refused.

use std::time::{Duration, Instant};

use text_editor_protocol::{Answer, Call, FileId, Problem};
use text_editor_text::{Change, Selection, Selections, Side, Text};

use super::prompts::Purpose;
use super::{Editor, Effect, Opening, Waiting, explain};
use crate::file::OnDisk;

/// The longest time in which the host reports a deleted file. It checks the files twice in a second.
const REPORT: Duration = Duration::from_secs(2);

impl Editor {
    /// Handles a change of an open file on the disk. A file without unsaved changes follows it. A file
    /// that the editor itself has deleted is in the recycle bin or in Git.
    pub(super) fn hear_disk(&mut self, id: FileId, is_gone: bool) -> Vec<Effect> {
        let is_own = self.is_changing_files();
        let Some(index) = self.index(id) else { return Vec::new() };
        if !is_gone {
            if self.files[index].is_deleted() {
                self.files[index].on_disk = OnDisk::Same;
            }
            return self.follow_disk(index);
        }
        // The next save creates the file again, so it has nothing to overwrite.
        self.files[index].on_disk = if is_own { OnDisk::Same } else { OnDisk::Deleted };
        if !self.is_moving(id) {
            self.tell_of_disk(self.files[index].deleted());
        }
        Vec::new()
    }

    /// Notes the end of an action that can delete files, because the host reports them a bit later.
    pub(super) fn note_end(&mut self, waiting: Option<&Waiting>) {
        if waiting.is_some_and(Waiting::changes_files) {
            self.last_work = Some(Instant::now());
        }
    }

    /// Whether the editor itself is deleting files, or has just done so.
    fn is_changing_files(&self) -> bool {
        self.last_work.is_some_and(|end| end.elapsed() < REPORT)
            || self.waiting.values().any(Waiting::changes_files)
    }

    /// Whether the editor itself is moving or deleting files, or reopens this file after a move.
    fn is_moving(&self, id: FileId) -> bool {
        self.waiting.values().any(|waiting| {
            waiting.is_work()
                || matches!(waiting, Waiting::Open(Opening::Moved { file }) if *file == id)
        })
    }

    /// Loads the new version of a file from the disk, or marks a file with unsaved changes, so that
    /// the next save asks first.
    pub(super) fn follow_disk(&mut self, index: usize) -> Vec<Effect> {
        let file = &mut self.files[index];
        if !file.is_modified() {
            return self.reload(index, false);
        }
        file.on_disk = OnDisk::Changed;
        let name = file.name();
        self.message = format!("{name} changed on disk. Saving asks before it overwrites the file");
        Vec::new()
    }

    /// Loads the version on the disk after an undo or a redo that leaves no unsaved changes.
    pub(super) fn follow_disk_again(&mut self, index: usize) -> Vec<Effect> {
        let file = &mut self.files[index];
        if !file.is_changed_on_disk() || file.is_modified() {
            return Vec::new();
        }
        file.on_disk = OnDisk::Same;
        self.follow_disk(index)
    }

    /// Requests the content of a file on the disk. With `reverts`, it also replaces unsaved changes.
    fn reload(&mut self, index: usize, mut reverts: bool) -> Vec<Effect> {
        let file = &self.files[index];
        let (Some(id), revision) = (file.id(), file.revision) else { return Vec::new() };
        reverts |= self.stop_reload(id);
        let waiting = Waiting::Reload { file: id, revision, reverts };
        vec![self.send(Call::Reload { file: id }, waiting)]
    }

    /// Ignores the response to a pending `Reload` of a file. Returns whether it was a
    /// `revert-file`.
    pub(super) fn stop_reload(&mut self, id: FileId) -> bool {
        let mut reverted = false;
        for waiting in self.waiting.values_mut() {
            if let Waiting::Reload { file, reverts, .. } = *waiting
                && file == id
            {
                reverted |= reverts;
                *waiting = Waiting::GivenUp;
            }
        }
        reverted
    }

    /// Replaces the document with the content from the disk, as one undo step. If the user has
    /// typed since the request, a file with changes of its own is only marked.
    pub(super) fn receive_reload(
        &mut self,
        id: FileId,
        revision: u64,
        reverts: bool,
        result: Result<Answer, Problem>,
    ) -> Vec<Effect> {
        let Some(index) = self.index(id) else { return Vec::new() };
        let text = match result {
            Ok(Answer::Text(text)) => text,
            Ok(_) => return Vec::new(),
            Err(problem) => {
                let file = &mut self.files[index];
                if !reverts {
                    file.on_disk = OnDisk::Changed;
                }
                self.message = format!("Could not reload {}: {}", file.name(), explain(&problem));
                return Vec::new();
            }
        };
        if self.files[index].revision != revision {
            return if reverts { self.reload(index, true) } else { self.follow_disk(index) };
        }
        let change = self.files[index].change_to(&text);
        let document = &self.files[index].document;
        let selections = with_their_lines(document.selections(), document.text(), &change);
        let effects = self.change(index, &change, None);
        let file = &mut self.files[index];
        file.document.select(&selections);
        let step = file.document.seal_step();
        file.document.set_saved(Some(step));
        file.on_disk = OnDisk::Same;
        let text = format!("Reloaded {}", self.files[index].name());
        if reverts {
            self.message = text;
        } else if !effects.is_empty() {
            self.tell_of_disk(text);
        }
        effects
    }

    /// Shows a message about a file that follows the disk. A message in a buffer of the Git view stays,
    /// because the same change of the disk can be the reason for it, such as a discard, or a commit
    /// that did not happen.
    fn tell_of_disk(&mut self, text: String) {
        if self.file().git.is_none() || self.message.is_empty() {
            self.message = text;
        }
    }

    pub(super) fn ask_to_revert(&mut self) -> Vec<Effect> {
        if self.in_results() {
            return self.renew_results();
        }
        let Some(file) = self.file().id() else {
            self.message = "No file is open".into();
            return Vec::new();
        };
        if !self.is_modified() {
            return self.revert(file);
        }
        let label = format!("{}. Discard the changes? (y/n) ", self.file().not_saved());
        self.ask(label, Purpose::Revert { file });
        Vec::new()
    }

    pub(super) fn revert(&mut self, file: FileId) -> Vec<Effect> {
        self.index(file).map_or_default(|index| self.reload(index, true))
    }

    /// Sends the whole text of a file after the host refused the edit with the ID `call`. The host
    /// also refuses the edits after it, up to this message.
    pub(super) fn replace_text(&mut self, call: u64, id: FileId) -> Vec<Effect> {
        let next = self.next_call;
        let Some(index) = self.index(id) else { return Vec::new() };
        let file = &mut self.files[index];
        if call < file.replaced {
            return Vec::new();
        }
        file.replaced = next;
        let (text, edits) = (file.document.text().to_string(), file.revision);
        self.message =
            format!("The host refused a change of {} and received the whole text", file.name());
        vec![self.send(Call::Replace { file: id, text, edits }, Waiting::Nothing)]
    }
}

/// Returns the selections of the same text after a change of `text`. A cursor at the start of a line
/// stays in its line if the change inserts whole lines before that line.
pub fn with_their_lines(selections: &Selections, text: &Text, change: &Change) -> Selections {
    let at = selections.primary().head;
    let is_cursor = selections.len() == 1 && selections.primary().is_empty();
    let is_start = text.line_start(text.place(at).line) == at;
    let inserts =
        change.edits().iter().any(|edit| edit.range == (at..at) && edit.text.ends_with('\n'));
    if is_cursor && is_start && inserts {
        return Selections::new(vec![Selection::cursor(change.map(at, Side::After))]);
    }
    selections.moved(change)
}
