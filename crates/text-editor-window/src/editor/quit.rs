use text_editor_protocol::{Answer, Call, Problem};

use super::prompts::Purpose;
use super::questions::Blocked;
use super::{Editor, Effect, Waiting};
use crate::command::Command;
use crate::file::File;

impl Editor {
    /// Quits, but first asks about unsaved files and running file operations, then about the work of
    /// plugins, and then about the program in the terminal.
    pub(super) fn ask_to_quit(&mut self) -> Vec<Effect> {
        let running = || self.running_work().or_else(|| self.running_push());
        let Some(unsaved) = self.unsaved().or_else(running) else {
            return self.ask_about_plugins();
        };
        self.ask(format!("{unsaved}. Quit anyway? (y/n) "), Purpose::QuitAnyway);
        Vec::new()
    }

    /// Asks about the work that a plugin has not finished, such as the running code of a file.
    pub(super) fn ask_about_plugins(&mut self) -> Vec<Effect> {
        let running = || self.files.iter().find_map(File::running_code);
        let Some(unfinished) = self.code.unfinished().or_else(running) else {
            return self.ask_about_program();
        };
        self.ask(format!("{unfinished}. Quit anyway? (y/n) "), Purpose::QuitWithPlugins);
        Vec::new()
    }

    /// Closes the current buffer, but first asks about its running code and then about its unsaved
    /// text.
    pub(super) fn ask_about_code(&mut self) -> Vec<Effect> {
        let Some(running) = self.file().running_code() else { return self.close_current() };
        self.ask(format!("{running}. Stop it? (y/n) "), Purpose::StopCode);
        Vec::new()
    }

    pub(super) fn close_current(&mut self) -> Vec<Effect> {
        if !self.file().is_unsaved() {
            return self.close(self.file().id());
        }
        self.ask_to_close();
        Vec::new()
    }

    /// Shows the question about the unsaved text of a buffer before it closes.
    fn ask_to_close(&mut self) {
        let (file, unsaved) = (self.file().id(), self.file().not_saved());
        let label = match file {
            Some(_) if !self.is_modified() => "Save it (s), close it (d) or cancel (n)?",
            Some(_) => "Save it (s), discard the changes (d) or cancel (n)?",
            None if self.file().listing.is_some() => "Discard them (d) or cancel (n)?",
            None => "Discard it (d) or cancel (n)?",
        };
        self.ask(format!("{unsaved}. {label} "), Purpose::CloseChanged { file });
    }

    /// Saves the file if it has changed or is deleted, and quits after that.
    pub(super) fn save_and_quit(&mut self) -> Vec<Effect> {
        let is_changed = self.is_modified() || self.file().is_deleted();
        let mut effects = if is_changed { self.run(Command::Save) } else { Vec::new() };
        if self.prompt.is_none() && self.is_saved_for(Blocked::Command(Command::Quit)) {
            effects.extend(self.ask_to_quit());
        }
        effects
    }

    /// Requests the name of the program that runs in the terminal. The prompt opens before the
    /// response, as in [`Editor::ask_for_program`]. Without a terminal or a host, this quits.
    pub(super) fn ask_about_program(&mut self) -> Vec<Effect> {
        let terminal = self.terminal.as_ref().and_then(|terminal| terminal.id);
        let Some(terminal) = terminal.filter(|_| self.ended.is_none()) else {
            return self.quit();
        };
        self.ask(String::new(), Purpose::QuitWithProgram { program: None });
        let limit = Effect::Limit(self.next_call);
        vec![self.send(Call::Program { terminal }, Waiting::LastProgram), limit]
    }

    /// Asks about the program, or quits if none runs or the host does not answer.
    pub(super) fn receive_last_program(&mut self, result: Result<Answer, Problem>) -> Vec<Effect> {
        let waits = Purpose::QuitWithProgram { program: None };
        if self.prompt.as_ref().is_none_or(|prompt| prompt.purpose != waits) {
            return Vec::new();
        }
        self.prompt = None;
        let Ok(Answer::Program(Some(program))) = result else { return self.quit() };
        let label = format!("{program} is running in the terminal. Quit anyway? (y/n) ");
        self.ask(label, Purpose::QuitWithProgram { program: Some(program) });
        Vec::new()
    }
}
