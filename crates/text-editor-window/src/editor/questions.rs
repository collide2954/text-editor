use text_editor_protocol::Call;

use super::{Editor, Effect, Waiting};
use crate::question::Question;

impl Editor {
    /// Asks without the keyboard, and never the same thing again after a no.
    pub(super) fn raise(&mut self, question: Question) {
        if !self.asking.contains(&question) && !self.refused.contains(&question) {
            self.asking.push_back(question);
        }
    }

    pub(super) fn say_yes(&mut self) -> Vec<Effect> {
        match self.asking.pop_front() {
            Some(Question::Run { plugin, program, .. }) => {
                vec![self.send(Call::Allow { plugin, program }, Waiting::Nothing)]
            }
            None => self.has_no_question(),
        }
    }

    pub(super) fn say_no(&mut self) -> Vec<Effect> {
        let Some(question) = self.asking.pop_front() else { return self.has_no_question() };
        self.message = question.refusal();
        self.refused.push(question);
        Vec::new()
    }

    fn has_no_question(&mut self) -> Vec<Effect> {
        self.message = "Nothing asks for an answer".into();
        Vec::new()
    }
}
