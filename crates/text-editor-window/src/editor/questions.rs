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

    /// The question for the line at the bottom, unless something else has the line.
    pub(super) fn shown_question(&mut self) -> Option<String> {
        if self.prompt.is_some() || !self.pending.is_empty() || !self.message.is_empty() {
            return None;
        }
        let question = self.asking.front()?;
        self.seen = Some(question.clone());
        // A program in the terminal gets the other keys.
        let in_terminal = self.in_pane && !self.in_documentation();
        let (yes, no) =
            if in_terminal { ("M-x answer-yes", "M-x answer-no") } else { ("C-c y", "C-c n") };
        Some(question.text(yes, no))
    }

    /// Takes the question that the user has read. One that something else covered shows up now, and
    /// waits for the next answer.
    fn take_question(&mut self) -> Option<Question> {
        if self.asking.is_empty() {
            self.message = "Nothing asks for an answer".into();
            return None;
        }
        self.message.clear();
        if self.seen.take().as_ref() == self.asking.front() {
            self.asking.pop_front()
        } else {
            None
        }
    }

    pub(super) fn say_yes(&mut self) -> Vec<Effect> {
        match self.take_question() {
            Some(question @ Question::Run { .. }) => {
                let waits = self.after_yes.take_if(|(own, _)| *own == question);
                let Question::Run { plugin, program, .. } = question else { return Vec::new() };
                let mut effects =
                    vec![self.send(Call::Allow { plugin, program }, Waiting::Nothing)];
                effects.extend(waits.map_or_default(|(_, command)| self.run(command)));
                effects
            }
            Some(Question::Install { id, .. }) => self.install(id),
            Some(Question::Update { release, name, .. }) => {
                self.message = format!("Downloading the {name} plugin {}", release.version);
                vec![Effect::Plugins(PluginJob::Download(Download::Update(release)))]
            }
            None => Vec::new(),
        }
    }

    pub(super) fn say_no(&mut self) -> Vec<Effect> {
        let Some(question) = self.take_question() else { return Vec::new() };
        self.message = question.refusal();
        // The user asks for updates with a command, and can do it again.
        if !matches!(question, Question::Update { .. }) {
            self.refused.push(question);
        }
        Vec::new()
    }
}
