//! The `*commit*` buffer for the message of a commit, with the changes below it.

use text_editor_protocol::{Answer, Area, Call, CommitContent, Draft, Problem};
use text_editor_text::{Document, Text};

use super::{GitAct, GitCall, GitQuestion, names};
use crate::editor::prompts::Purpose;
use crate::editor::questions::Blocked;
use crate::editor::reading::Cover;
use crate::editor::{Editor, Effect, Waiting, explain};
use crate::file::File;
use crate::git_view::{DiffPane, GitBuffer, Message, Status};

impl File {
    pub(in crate::editor) fn commit_message(&self) -> Option<&Message> {
        self.git.as_deref()?.message()
    }

    fn commit_message_mut(&mut self) -> Option<&mut Message> {
        match self.git.as_deref_mut()? {
            GitBuffer::Message(message) => Some(message),
            GitBuffer::Status(_) | GitBuffer::Log(_) => None,
        }
    }
}

impl Editor {
    fn message_index(&self) -> Option<usize> {
        self.files.iter().position(|file| file.commit_message().is_some())
    }

    pub(super) fn ask_for_draft(&mut self, content: CommitContent) -> Vec<Effect> {
        let folder = self.status().map(|status| status.repository().folder.clone());
        let Some(folder) = folder else { return Vec::new() };
        let waiting = Waiting::Git(GitCall::Draft { content, is_again: false });
        vec![self.send(Call::Draft { folder, content }, waiting)]
    }

    /// Opens the message, unless a question comes first.
    pub(super) fn receive_draft(&mut self, content: CommitContent, draft: Draft) {
        if self.prompt.is_some() {
            return;
        }
        let is_merge = self.status().is_some_and(Status::is_merging);
        if content == CommitContent::Staged && draft.files.is_empty() && !is_merge {
            self.ask_to_commit_all();
            return;
        }
        if let Some(branch) = &draft.pushed_to {
            let label = format!("The last commit is already on {branch}. Change it anyway? (y/n) ");
            self.ask(label, Purpose::Git(GitQuestion::AmendPushed(Box::new(draft))));
            return;
        }
        self.open_message(content, draft);
    }

    /// Offers a commit of all changes in tracked files, because no change is staged.
    fn ask_to_commit_all(&mut self) {
        let files = self.status().map_or(&[][..], |status| &status.repository().files);
        let own = |area: Area| files.iter().filter(move |file| file.area == area);
        let (changed, new) = (own(Area::Unstaged).count(), own(Area::Untracked).count());
        if changed == 0 {
            self.message = if new == 0 {
                "There are no changes to commit".into()
            } else {
                "Nothing is staged, and only new files are here".into()
            };
            return;
        }
        let without = if new == 0 {
            String::new()
        } else {
            format!(", but not the new {}", names(own(Area::Untracked)))
        };
        // `*git*` lists the changed files, so the line has their number and room for the new ones.
        let changed = match changed {
            1 => names(own(Area::Unstaged)),
            count => format!("all {count} changed files"),
        };
        let label = format!("Nothing is staged. Commit {changed}{without}? (y/n) ");
        self.ask(label, Purpose::Git(GitQuestion::CommitAll));
    }

    pub(super) fn open_message(&mut self, content: CommitContent, draft: Draft) {
        let Some(repository) = self.status().map(Status::repository) else { return };
        let (folder, branch) = (repository.folder.clone(), repository.branch.clone());
        let is_amended = content == CommitContent::Amended;
        if let Some(index) = self.message_index() {
            let old = self.files[index].commit_message();
            let is_same = old.is_some_and(|old| {
                old.folder == folder && (old.content == CommitContent::Amended) == is_amended
            });
            if !is_same && self.files[index].is_modified() {
                self.show(index);
                self.message = "Commit or cancel this message first".into();
                return;
            }
            if is_same {
                self.show(index);
                self.take_draft(content, draft);
                return;
            }
            self.remove(index);
        }
        let kept = self.git_view.canceled.take_if(|(own, _)| *own == is_amended);
        let is_kept = kept.is_some();
        let text = kept.map_or_else(|| draft.message.clone(), |(_, text)| text);
        let mut document = Document::new(Text::from(text.as_str()));
        if is_kept {
            document.set_saved(None);
        }
        let (is_sent, hides_diff) = (false, false);
        let message = Message { folder, branch, content, id: 0, is_sent, hides_diff };
        self.files.push(File::of_git(GitBuffer::Message(message), document));
        self.in_pane = false;
        self.show(self.files.len() - 1);
        self.take_draft(content, draft);
    }

    /// Shows the changes of a draft below the message.
    fn take_draft(&mut self, content: CommitContent, draft: Draft) {
        let Some(index) = self.message_index() else { return };
        let Some(message) = self.files[index].commit_message_mut() else { return };
        (message.content, message.id, message.hides_diff) = (content, draft.id, false);
        let title = message.title();
        self.covers.diff = Some(Box::new(DiffPane::new(title, draft.files)));
        self.fit_cover();
    }

    pub(super) fn renew_message(&mut self, draft: Draft) {
        let content = self.message_index().and_then(|index| self.files[index].commit_message());
        if let Some(content) = content.map(|message| message.content) {
            self.take_draft(content, draft);
            self.message = "The changes are different now. Look at them and commit again".into();
        }
    }

    pub(super) fn finish_message(&mut self) -> Vec<Effect> {
        let Some(own) = self.file().commit_message().cloned() else {
            self.message = "This command works only in the *commit* buffer".into();
            return Vec::new();
        };
        let message = self.document().text().to_string();
        if message.trim().is_empty() {
            self.message = "The message is empty".into();
            return Vec::new();
        }
        if own.is_sent {
            self.message = "The commit is running".into();
            return Vec::new();
        }
        if let Some(own) = self.file_mut().commit_message_mut() {
            own.is_sent = true;
        }
        let Message { folder, content, id, .. } = own;
        let call = Call::CommitDraft { folder, content, id, message };
        vec![self.send(call, Waiting::Git(GitCall::Commit))]
    }

    pub(super) fn receive_committed(&mut self, result: Result<Answer, Problem>) -> Vec<Effect> {
        let index = self.message_index();
        if let Some(own) = index.and_then(|index| self.files[index].commit_message_mut()) {
            own.is_sent = false;
        }
        match result {
            Ok(Answer::Committed { summary }) => {
                self.message = format!("Committed {summary}");
                self.git_view.undo = None;
                self.close_message();
            }
            Ok(_) => {}
            Err(Problem::Outdated) => {
                let own = index.and_then(|index| self.files[index].commit_message());
                let Some(Message { folder, content, .. }) = own.cloned() else {
                    return Vec::new();
                };
                let waiting = Waiting::Git(GitCall::Draft { content, is_again: true });
                return vec![self.send(Call::Draft { folder, content }, waiting)];
            }
            Err(Problem::GitFailed { reason, output, .. }) => {
                self.message = reason;
                if output.lines().count() > 1
                    && let Some(pane) = &mut self.covers.diff
                {
                    pane.set_output(&output);
                    self.fit_cover();
                }
            }
            Err(problem @ Problem::NotTrusted { .. }) => {
                self.receive_refusal(problem, Blocked::Git(Box::new(GitAct::Commit)));
            }
            Err(problem) => self.message = explain(&problem),
        }
        self.refresh_status()
    }

    /// Closes the message without a commit, and keeps its text for the next one.
    pub(super) fn cancel_message(&mut self) {
        let Some(own) = self.file().commit_message() else {
            self.message = "This command works only in the *commit* buffer".into();
            return;
        };
        if own.is_sent {
            self.message = "The commit is running".into();
            return;
        }
        let is_amended = own.content == CommitContent::Amended;
        let text = self.document().text().to_string();
        let is_kept = self.is_modified() && !text.trim().is_empty();
        self.message = "Canceled".into();
        if is_kept {
            let keys = if is_amended { "c a" } else { "c c" };
            self.message = format!("Canceled. The text comes back with {keys}");
            self.git_view.canceled = Some((is_amended, text));
        }
        self.close_message();
    }

    /// Removes the buffer of the message, and shows `*git*` in its place.
    fn close_message(&mut self) {
        let Some(index) = self.message_index() else { return };
        let is_shown = index == self.current;
        if is_shown && let Some(status) = self.status_index() {
            self.show(status);
        }
        // Without unsaved text, `show` can remove another buffer.
        if let Some(index) = self.message_index() {
            self.remove(index);
        }
        self.covers.diff = None;
        self.follow_message();
    }

    /// Opens the pane with the changes below the message, and closes it below any other buffer.
    pub(in crate::editor) fn follow_message(&mut self) {
        let mut visible = self.files.iter().filter(|file| file.is_visible());
        let own = visible.find_map(File::commit_message);
        let own = own.filter(|_| self.covers.diff.is_some());
        let is_wanted = own.is_some_and(|own| !own.hides_diff);
        if self.cover == Some(Cover::Diff) && own.is_none() {
            self.cover = None;
            self.in_pane = false;
            self.leaving = None;
            self.file_mut().follows = true;
        } else if is_wanted && matches!(self.cover, None | Some(Cover::Commit)) && !self.in_pane {
            self.cover = Some(Cover::Diff);
            self.covers.commit = None;
            self.leaving = None;
            self.fit_cover();
            self.file_mut().follows = true;
        }
    }

    /// Notes that the user has closed the pane below the message.
    pub(in crate::editor) fn hide_diff(&mut self) {
        let message = self.files.iter_mut().find_map(File::commit_message_mut);
        if let Some(own) = message {
            own.hides_diff = true;
        }
    }
}
