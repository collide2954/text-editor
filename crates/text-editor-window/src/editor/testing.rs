use std::ops::Range;

use text_editor_protocol::{Answer, Call, FileId, Problem};

use super::questions::Blocked;
use super::{Editor, Effect, Waiting};
use crate::command::Command;
use crate::path;
use crate::terminal::Input;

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
            Ok(Answer::Command(words)) => {
                let folder = self.index(file).and_then(|at| path::folder(self.files[at].path()));
                let Some(folder) = folder.map(str::to_owned) else { return Vec::new() };
                return self.run_in_terminal(Input::Command { folder, words });
            }
            Ok(_) => {}
            Err(problem) => self.receive_refusal(problem, Blocked::Command(command)),
        }
        Vec::new()
    }

    /// Requests the selected code, or without a selection the cell or the line at the cursor.
    pub(super) fn run_code(&mut self) -> Vec<Effect> {
        let Some(file) = self.file().id() else {
            self.message = "No file is open".into();
            return Vec::new();
        };
        let Range { start, end } = self.document().selections().primary().range();
        vec![self.send(Call::Code { file, start, end }, Waiting::Code)]
    }

    pub(super) fn receive_code(&mut self, result: Result<Answer, Problem>) -> Vec<Effect> {
        match result {
            Ok(Answer::Code(code)) => return self.run_in_terminal(Input::Code(code)),
            Ok(_) => {}
            Err(problem) => self.receive_refusal(problem, Blocked::Command(Command::RunCode)),
        }
        Vec::new()
    }

    /// Runs a command or code in the terminal below the file, without moving the keyboard focus to
    /// it.
    pub(super) fn run_in_terminal(&mut self, input: Input) -> Vec<Effect> {
        if self.in_documentation() {
            self.end_search();
            self.in_pane = false;
        }
        self.cover = None;
        let mut effects = self.start_terminal();
        let Some(terminal) = &mut self.terminal else { return effects };
        match terminal.id {
            Some(terminal) => effects.push(self.send(input.call(terminal), Waiting::Nothing)),
            None => terminal.waiting = Some(input),
        }
        effects
    }
}
