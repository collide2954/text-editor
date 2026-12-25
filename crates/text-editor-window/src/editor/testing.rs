use text_editor_protocol::{Answer, Call, FileId, Problem};

use super::questions::Blocked;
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
            Err(Problem::NotAllowed { plugin, name, program }) => {
                self.block(Question::Run { plugin, name, program }, Blocked::Command(command));
            }
            Err(Problem::NotTrusted { project, program }) => {
                self.block(Question::Trust { project, program }, Blocked::Command(command));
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
