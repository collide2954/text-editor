use text_editor_interface::text::{plain, wrap};
use text_editor_protocol::{Call, FileId, Problem};

use super::git_view::GitAct;
use super::{Editor, Effect, Waiting, explain};
use crate::command::Command;
use crate::plugins::{Download, PluginJob};
use crate::question::Question;
use crate::screen::{Row, cut, length as cells};

/// An action that waits for the answer to a question, or for the end of a save.
#[derive(Clone, Debug)]
pub enum Blocked {
    Command(Command),
    PluginCommand(String),
    Stage { file: FileId, name: String },
    Commit { file: FileId, message: String },
    Environment { file: FileId, folder: Option<String> },
    Git(Box<GitAct>),
}

impl Editor {
    /// Queues a question that does not take the keyboard focus, unless it is already in the queue
    /// or was refused before.
    pub(super) fn raise(&mut self, question: Question) {
        let mut known = self.asking.iter().chain(&self.refused);
        if !known.any(|other| other.is_same(&question)) {
            self.asking.push_back(question);
        }
    }

    /// Shows a question before all others and in place of the message, and keeps the action that it
    /// blocks. The user has just requested the action, so an earlier refusal does not count.
    fn block(&mut self, question: Question, action: Blocked) {
        self.asking.retain(|other| !other.is_same(&question));
        self.asking.push_front(question.clone());
        self.after_yes = Some((question, action));
        self.message.clear();
    }

    /// Shows the question of a refusal and keeps the action, or shows the error.
    pub(super) fn receive_refusal(&mut self, problem: Problem, action: Blocked) {
        match problem {
            Problem::NotAllowed { plugin, name, programs } => {
                self.block(Question::Run { plugin, name, programs }, action);
            }
            Problem::RightsMissing { plugin, name, rights } => {
                self.block(Question::Rights { plugin, name, rights }, action);
            }
            Problem::NotTrusted { project, program } => {
                self.block(Question::Trust { project, program }, action);
            }
            problem => self.message = explain(&problem),
        }
    }

    /// Runs the action that a question has blocked.
    pub(super) fn unblock(&mut self, question: &Question) -> Vec<Effect> {
        let blocked = self.after_yes.take_if(|(own, _)| own.is_same(question));
        blocked.map_or_default(|(_, action)| self.perform(action))
    }

    /// Runs an action that has waited.
    pub(super) fn perform(&mut self, action: Blocked) -> Vec<Effect> {
        match action {
            Blocked::Command(command) => self.run(command),
            Blocked::PluginCommand(name) => self.run_plugin_command(&name),
            Blocked::Stage { file, name } => {
                vec![self.send(Call::Stage { file }, Waiting::Stage { file, name })]
            }
            Blocked::Commit { file, message } => self.commit(Some(file), &message),
            Blocked::Git(act) => self.perform_in_git(*act),
            Blocked::Environment { file, folder } => self.use_environment(file, folder),
        }
    }

    /// Returns the question for the minibuffer in lines that fit into the window, unless a prompt, a
    /// key sequence or a message is shown there. A question that is too long for one line has the
    /// keys for the answers on its last line, and at most `most` lines before it. Without room for
    /// them, it stays on one line.
    pub(super) fn shown_question(&mut self, most: usize) -> Option<(Vec<Row>, String)> {
        if self.prompt.is_some() || !self.pending.is_empty() || !self.message.is_empty() {
            return None;
        }
        let question = self.asking.front()?;
        self.seen = Some(question.clone());
        // In the terminal, the program receives `C-c`.
        let in_terminal = self.in_pane && !self.in_documentation();
        let (yes, no) =
            if in_terminal { ("M-x answer-yes", "M-x answer-no") } else { ("C-c y", "C-c n") };
        let file = question.plugin().and_then(|id| self.active_plugin(id)?.file.as_deref());
        let (question, keys) = (question.text(file), format!("{yes} for yes, {no} for no"));
        let line = format!("{question} {keys}");
        let width = self.size.1;
        if cells(&line) <= width || most == 0 {
            return Some((Vec::new(), line));
        }
        let mut lines = wrap(&question, width);
        if lines.len() > most {
            // The last line gets the rest of the question, so that its end has an ellipsis.
            let rest = lines.split_off(most - 1).join(" ");
            lines.push(cut(&rest, width));
        }
        Some((lines.iter().map(|line| Row::plain(line)).collect(), keys))
    }

    /// Returns the message or the question of a prompt in lines that fit into the window, if it is too
    /// long for the minibuffer. At most `most` lines are above the minibuffer, which has the rest.
    pub(super) fn long_line(&self, most: usize) -> Option<(Vec<Row>, String)> {
        /// The cells for the space and the cursor after a question.
        const CURSOR: usize = 2;
        let (text, width) = match &self.prompt {
            Some(prompt) if prompt.is_question() => {
                (&prompt.label, self.size.1.saturating_sub(CURSOR))
            }
            Some(_) => return None,
            None if self.is_waiting() || self.is_delayed() => return None,
            None => (&self.message, self.size.1),
        };
        let text = plain(text);
        if most == 0 || cells(text.trim_end()) <= width {
            return None;
        }
        let mut lines = wrap(&text, width);
        lines.truncate(most.min(lines.len() - 1));
        // The rest is a part of the text itself, because a long path is split without a space.
        let rest = lines.iter().fold(text.as_str(), |rest, line| {
            rest.trim_start().strip_prefix(line.as_str()).unwrap_or(rest)
        });
        let rest = rest.trim_start().replace('\n', " ");
        Some((lines.iter().map(|line| Row::plain(line)).collect(), rest))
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
        let Some(question) = self.take_question() else { return Vec::new() };
        let mut effects = Vec::new();
        match question.clone() {
            Question::Run { plugin, programs, .. } => {
                effects.push(self.send(Call::Allow { plugin, programs }, Waiting::Nothing));
            }
            Question::Rights { plugin, rights, .. } => {
                effects.push(self.send(Call::AllowRights { plugin, rights }, Waiting::Nothing));
            }
            Question::Trust { project, .. } => effects.push(self.trust(project, false)),
            Question::Install { id, .. } => return self.install(id),
            Question::Recover { owners } => return self.recover(owners),
            Question::Update { release, name, .. } => {
                self.message = format!("Downloading the {name} plugin {}", release.version);
                return vec![Effect::Plugins(PluginJob::Download(Download::Update(release)))];
            }
        }
        effects.extend(self.unblock(&question));
        effects
    }

    pub(super) fn say_no(&mut self) -> Vec<Effect> {
        let Some(question) = self.take_question() else { return Vec::new() };
        self.message = question.refusal();
        self.after_yes.take_if(|(own, _)| own.is_same(&question));
        // `update-plugins` can offer the same update again.
        if !matches!(question, Question::Update { .. }) {
            self.refused.push(question);
        }
        Vec::new()
    }
}
