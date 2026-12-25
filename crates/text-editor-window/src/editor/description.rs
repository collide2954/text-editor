use text_editor_protocol::{Answer, Call, Problem};

use super::prompts::Prompt;
use super::{Cover, Editor, Effect, Here, Waiting, explain};
use crate::command::Command;
use crate::documentation::Documentation;
use crate::screen::Pane;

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
            _ if self.here() != Some(here) || self.is_searching() => {}
            Ok(Answer::Description { title, text }) if !(title.is_empty() && text.is_empty()) => {
                self.help = Some(Documentation::help(&title, &text));
                self.read_in(Cover::Help);
            }
            Ok(_) => self.message = "No documentation found".into(),
            Err(problem) => self.message = explain(&problem),
        }
    }

    /// Returns the document that covers the terminal pane.
    pub(super) const fn covering(&mut self) -> Option<&mut Documentation> {
        match self.cover {
            Some(Cover::Help) => self.help.as_mut(),
            Some(Cover::Completions) => self.completions.as_mut(),
            Some(Cover::Preview) => match &mut self.preview {
                Some(preview) => Some(&mut preview.text),
                None => None,
            },
            None => None,
        }
    }

    pub(super) fn read_in(&mut self, cover: Cover) {
        self.cover = Some(cover);
        self.in_pane = true;
        self.file_mut().follows = true;
    }

    /// Closes the pane with the document. `*help*` and `*Completions*` are kept as buffers.
    pub(super) fn close_documentation(&mut self) {
        let height = self.pane_height();
        let pane = self.covering().map(|covering| covering.pane(height, true));
        self.leaving = pane.filter(|_| self.terminal.is_none()).map(Pane::Documentation);
        self.cover = None;
        self.in_pane = false;
        self.file_mut().follows = true;
    }

    /// Closes the pane with the document, and deletes its buffer.
    pub(super) fn drop_documentation(&mut self) {
        let cover = self.cover;
        self.close_documentation();
        match cover {
            Some(Cover::Help) => self.help = None,
            Some(Cover::Completions) => self.completions = None,
            Some(Cover::Preview) | None => {}
        }
    }

    pub(super) const fn in_documentation(&self) -> bool {
        self.in_pane && self.cover.is_some()
    }

    pub fn scroll_pane(&mut self, lines: isize) {
        if self.prompt.as_ref().is_some_and(Prompt::has_pane) {
            self.scroll_completions(lines);
            return;
        }
        let height = self.pane_height();
        if let Some(covering) = self.covering() {
            covering.scroll(lines, height);
        }
    }

    /// Runs a command while the document has the keyboard focus. Returns `None` for a command that
    /// works as usual, because it does not move the cursor or edit text.
    pub(super) fn read(&mut self, command: Command) -> Option<Vec<Effect>> {
        let page = isize::try_from(self.pane_height().saturating_sub(1).max(1)).unwrap_or(1);
        match command {
            Command::Up => self.scroll_pane(-1),
            Command::Down => self.scroll_pane(1),
            Command::PageUp => self.scroll_pane(-page),
            Command::PageDown => self.scroll_pane(page),
            Command::StartOfFile => self.scroll_pane(isize::MIN),
            Command::EndOfFile => self.scroll_pane(isize::MAX),
            Command::Cancel => {}
            _ if command.works_on_text() => self.message = LEAVE.into(),
            _ => return None,
        }
        Some(Vec::new())
    }
}

pub const LEAVE: &str = "Press q to close this pane, or C-x o to switch to the file";
