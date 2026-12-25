use text_editor_protocol::{Answer, Call, FileId, Problem};

use super::{Editor, Effect, Waiting, explain};
use crate::command::Command;
use crate::question::Question;

impl Editor {
    /// Requests the command that runs the test at the cursor, or every test in the folder.
    pub(super) fn test(&mut self, command: Command) -> Vec<Effect> {
        let Some(here) = self.here() else {
            self.message = "No file is open".into();
            return Vec::new();
        };
        if self.is_modified() {
            self.message = format!("Save {} first", self.name());
            return Vec::new();
        }
        let position = (command == Command::RunTest).then_some(here.position);
        let call = Call::Test { file: here.file, position };
        vec![self.send(call, Waiting::Test { file: here.file, command })]
    }

    pub(super) fn receive_test(
        &mut self,
        file: FileId,
        command: Command,
        result: Result<Answer, Problem>,
    ) -> Vec<Effect> {
        match result {
            Ok(Answer::Command(words)) => return self.run_in_terminal(file, words),
            Ok(_) => {}
            // The user has just run the command, so an earlier refusal does not count, and this
            // question comes before all others.
            Err(Problem::NotAllowed { plugin, name, program }) => {
                let question = Question::Run { plugin, name, program };
                self.asking.retain(|other| *other != question);
                self.asking.push_front(question.clone());
                self.after_yes = Some((question, command));
            }
            Err(problem) => self.message = explain(&problem),
        }
        Vec::new()
    }

    /// Runs a command in the terminal below a file, without moving the keyboard focus to it.
    fn run_in_terminal(&mut self, file: FileId, words: Vec<String>) -> Vec<Effect> {
        if self.in_documentation() {
            self.end_search();
            self.in_pane = false;
        }
        self.cover = None;
        let mut effects = self.start_terminal();
        let Some(terminal) = &mut self.terminal else { return effects };
        match terminal.id {
            Some(terminal) => {
                effects.push(self.send(Call::Run { terminal, file, words }, Waiting::Nothing));
            }
            None => terminal.command = Some((file, words)),
        }
        effects
    }
}
