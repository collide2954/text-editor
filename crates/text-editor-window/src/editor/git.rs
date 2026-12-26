use text_editor_protocol::{Answer, Call, FileId, Problem};

use super::questions::Blocked;
use super::{Editor, Effect, Waiting};

impl Editor {
    pub(super) fn stage(&mut self) -> Vec<Effect> {
        let Some(file) = self.file().id() else {
            self.message = if self.is_modified() {
                format!("Save {} first", self.name())
            } else {
                "No file is open".into()
            };
            return Vec::new();
        };
        let action = Blocked::Stage { file, name: self.name().to_owned() };
        if self.is_saved_for(action.clone()) { self.perform(action) } else { Vec::new() }
    }

    pub(super) fn receive_stage(
        &mut self,
        file: FileId,
        name: String,
        result: Result<Answer, Problem>,
    ) {
        match result {
            Ok(_) => self.message = format!("Staged {name}"),
            Err(problem) => self.receive_refusal(problem, Blocked::Stage { file, name }),
        }
    }

    pub(super) fn commit(&mut self, file: Option<FileId>, message: &str) -> Vec<Effect> {
        let Some(file) = file else {
            self.message = "No file is open".into();
            return Vec::new();
        };
        let message = message.to_owned();
        let call = Call::Commit { file, message: message.clone() };
        vec![self.send(call, Waiting::Commit { file, message })]
    }

    pub(super) fn receive_commit(
        &mut self,
        file: FileId,
        message: String,
        result: Result<Answer, Problem>,
    ) {
        match result {
            Ok(Answer::Committed { summary }) => self.message = format!("Committed {summary}"),
            Ok(_) => {}
            Err(problem) => self.receive_refusal(problem, Blocked::Commit { file, message }),
        }
    }
}
