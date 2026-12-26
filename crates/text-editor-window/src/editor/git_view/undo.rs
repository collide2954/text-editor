//! The undo in the `*git*` buffer, which brings discarded changes back.

use text_editor_interface::text::plain_name;
use text_editor_protocol::{Answer, Call, Discard, GitStep, Problem};

use super::{GitAct, GitCall, GitQuestion, full, named};
use crate::editor::prompts::Purpose;
use crate::editor::questions::Blocked;
use crate::editor::{Editor, Effect, Waiting, explain};

/// The changes that an undo brings back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Undo {
    pub folder: String,
    pub id: String,
    pub paths: Vec<String>,
}

impl Editor {
    /// Whether the buffer has an undo that does not edit its text.
    pub(in crate::editor) fn has_own_undo(&self) -> bool {
        self.in_listing() || self.in_git_status()
    }

    pub(in crate::editor) fn undo_in_view(&mut self) -> Vec<Effect> {
        if self.in_git_status() { self.undo_in_git() } else { self.undo_in_listing() }
    }

    /// Brings the discarded changes back if the discard was the last act. Otherwise this looks for the
    /// last one and asks, because the user may have another act in mind.
    fn undo_in_git(&mut self) -> Vec<Effect> {
        let folder = self.status().map(|status| status.repository().folder.clone());
        let Some(folder) = folder else { return Vec::new() };
        if let Some(own) = self.git_view.undo.clone().filter(|own| own.folder == folder) {
            return self.undo_discard(own);
        }
        let waiting = Waiting::Git(GitCall::LastDiscard { folder: folder.clone() });
        vec![self.send(Call::Git { folder, step: GitStep::LastDiscard }, waiting)]
    }

    pub(super) fn receive_last_discard(&mut self, folder: String, result: Result<Answer, Problem>) {
        match result {
            Ok(Answer::LastDiscard(None)) => self.message = "There are no discarded changes".into(),
            Ok(Answer::LastDiscard(Some(Discard { id, paths, age }))) if self.prompt.is_none() => {
                let what = named(paths.iter().map(|path| plain_name(path)));
                let label = format!("Bring back {what}, discarded {}? (y/n) ", ago(age));
                let own = Undo { folder, id, paths };
                self.ask(label, Purpose::Git(GitQuestion::Undo(own)));
            }
            Ok(_) => {}
            Err(problem) => self.message = explain(&problem),
        }
    }

    pub(super) fn undo_discard(&mut self, own: Undo) -> Vec<Effect> {
        let is_changed = |path: &&String| {
            let index = self.with_path(&full(&own.folder, path));
            index.is_some_and(|index| self.files[index].is_modified())
        };
        if let Some(path) = own.paths.iter().find(is_changed) {
            self.message = format!("Save {} first", plain_name(path));
            return Vec::new();
        }
        let call = Call::Git {
            folder: own.folder.clone(),
            step: GitStep::UndoDiscard { id: own.id.clone() },
        };
        vec![self.send(call, Waiting::Git(GitCall::Undo(own)))]
    }

    pub(super) fn receive_undone(
        &mut self,
        own: Undo,
        result: Result<Answer, Problem>,
    ) -> Vec<Effect> {
        match result {
            Ok(Answer::Restored { paths }) => {
                self.message =
                    format!("Brought back {}", named(paths.iter().map(|path| plain_name(path))));
                self.git_view.undo = None;
            }
            Ok(_) => {}
            Err(problem) => {
                self.receive_refusal(problem, Blocked::Git(Box::new(GitAct::Undo(own))));
            }
        }
        self.refresh_status()
    }
}

/// Returns the time since a discard in words.
fn ago(seconds: u64) -> String {
    let (count, unit) = match seconds {
        0..60 => return "just now".into(),
        60..3_600 => (seconds / 60, "minute"),
        3_600..86_400 => (seconds / 3_600, "hour"),
        _ => (seconds / 86_400, "day"),
    };
    format!("{count} {unit}{} ago", if count == 1 { "" } else { "s" })
}
