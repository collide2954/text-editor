use text_editor_protocol::{Answer, Call, Problem};

use super::reading::Cover;
use super::{Editor, Effect, Here, Waiting, explain};
use crate::documentation::Documentation;

impl Editor {
    /// Returns the position of the cursor, if it is on a name and the minibuffer can show its type.
    /// The window calls [`Editor::describe`] after this value has not changed for a short time.
    pub fn resting(&self) -> Option<Here> {
        let file = self.file();
        let selections = file.document.selections();
        let is_quiet = self.prompt.is_none()
            && self.pending.is_empty()
            && self.message.is_empty()
            && !self.in_pane
            && self.list.is_none()
            && selections.len() == 1
            && selections.primary().is_empty()
            && file.name_at(file.cursor()).is_some()
            && file.fault_here().is_none();
        self.here().filter(|_| is_quiet)
    }

    /// Requests the type of the name at the cursor, unless the cursor has moved away from `here`.
    pub fn describe(&mut self, here: Here) -> Vec<Effect> {
        if self.resting() != Some(here) {
            return Vec::new();
        }
        let call = Call::Describe { file: here.file, position: here.position };
        vec![self.send(call, Waiting::Title(here))]
    }

    pub(super) fn receive_title(&mut self, here: Here, result: Result<Answer, Problem>) {
        if let Ok(Answer::Description { title, .. }) = result {
            self.title = Some((here, title.lines().next().unwrap_or_default().to_owned()));
        }
    }

    /// Returns the type of the name at the cursor, if the host has sent it.
    pub(super) fn title_here(&self) -> Option<&str> {
        let (here, title) = self.title.as_ref()?;
        (self.resting() == Some(*here)).then_some(title)
    }

    pub(super) fn ask_for_documentation(&mut self) -> Vec<Effect> {
        let Some(here) = self.here() else {
            self.message = "No file is open".into();
            return Vec::new();
        };
        let call = Call::Describe { file: here.file, position: here.position };
        vec![self.send(call, Waiting::Documentation(here))]
    }

    pub(super) fn receive_documentation(&mut self, here: Here, result: Result<Answer, Problem>) {
        match result {
            _ if self.here() != Some(here) || self.prompt.is_some() => {}
            Ok(Answer::Description { title, text }) if !(title.is_empty() && text.is_empty()) => {
                self.covers.help = Some(Documentation::help(&title, &text));
                self.read_in(Cover::Help);
            }
            Ok(_) => self.message = "No documentation found".into(),
            Err(problem) => self.message = explain(&problem),
        }
    }
}
