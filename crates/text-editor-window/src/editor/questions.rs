use text_editor_protocol::Call;

use super::{Editor, Effect, Waiting};
use crate::plugins::{Download, PluginJob};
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
            Some(Question::Install { id, .. }) => self.install(id),
            Some(Question::Update { release, name, .. }) => {
                self.message = format!("Downloading the {name} plugin {}", release.version);
                vec![Effect::Plugins(PluginJob::Download(Download::Update(release)))]
            }
            None => self.has_no_question(),
        }
    }

    pub(super) fn say_no(&mut self) -> Vec<Effect> {
        let Some(question) = self.asking.pop_front() else { return self.has_no_question() };
        self.message = question.refusal();
        // The user asks for updates with a command, and can do it again.
        if !matches!(question, Question::Update { .. }) {
            self.refused.push(question);
        }
        Vec::new()
    }

    fn has_no_question(&mut self) -> Vec<Effect> {
        self.message = "Nothing asks for an answer".into();
        Vec::new()
    }
}
