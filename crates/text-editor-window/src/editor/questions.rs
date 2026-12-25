use text_editor_protocol::Call;

use super::{Editor, Effect, Waiting};
use crate::plugins::{Download, PluginJob};
use crate::question::Question;

impl Editor {
    /// Queues a question that does not take the keyboard focus, unless it is already in the queue
    /// or was refused before.
    pub(super) fn raise(&mut self, question: Question) {
        let mut known = self.asking.iter().chain(&self.refused);
        if !known.any(|other| other.is_same(&question)) {
            self.asking.push_back(question);
        }
    }

    /// Returns the question for the minibuffer, unless a prompt, a key sequence or a message is
    /// shown there.
    pub(super) fn shown_question(&mut self) -> Option<String> {
        if self.prompt.is_some() || !self.pending.is_empty() || !self.message.is_empty() {
            return None;
        }
        let question = self.asking.front()?;
        self.seen = Some(question.clone());
        // In the terminal, the program receives `C-c`.
        let in_terminal = self.in_pane && !self.in_documentation();
        let (yes, no) =
            if in_terminal { ("M-x answer-yes", "M-x answer-no") } else { ("C-c y", "C-c n") };
        Some(question.text(yes, no))
    }

    /// Removes and returns the first question, if the minibuffer has shown it. A question that was
    /// hidden until now is shown instead, and waits for another answer.
    fn take_question(&mut self) -> Option<Question> {
        if self.asking.is_empty() {
            self.message = "No question to answer".into();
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
                let waits = self.after_yes.take_if(|(own, _)| own.is_same(&question));
                let Question::Run { plugin, program, .. } = question else { return Vec::new() };
                let mut effects =
                    vec![self.send(Call::Allow { plugin, program }, Waiting::Nothing)];
                effects.extend(waits.map_or_default(|(_, command)| self.run(command)));
                effects
            }
            Some(Question::Trust { project, .. }) => {
                vec![self.send(Call::Trust { project }, Waiting::Nothing)]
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
        // `update-plugins` can offer the same update again.
        if !matches!(question, Question::Update { .. }) {
            self.refused.push(question);
        }
        Vec::new()
    }
}
