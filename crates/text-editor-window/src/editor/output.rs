//! The output of the terminal as text, in place of the screen of the terminal.

use text_editor_protocol::{Answer, Call, Problem, Scrollback, TerminalId};

use super::reading::Cover;
use super::{Editor, Effect, Waiting, explain};
use crate::documentation::Documentation;
use crate::panes::Extent;
use crate::terminal::Terminal;

/// The text of the scrollback and the screen of the terminal.
#[derive(Debug, Default)]
pub struct Output {
    /// `None` until the host has sent the text.
    pub text: Option<Documentation>,
    /// The number of lines that the mouse wheel has scrolled before the text arrived.
    scrolled: isize,
}

impl Editor {
    /// Whether the terminal or its output has the keyboard focus.
    pub(super) const fn in_terminal(&self) -> bool {
        self.in_pane && matches!(self.cover, None | Some(Cover::Output))
    }

    /// Opens the output of the terminal as text, or returns to the shell.
    pub(super) fn read_terminal(&mut self) -> Vec<Effect> {
        if self.cover == Some(Cover::Output) {
            if self.in_pane {
                self.close_documentation();
            }
            self.in_pane = self.has_pane();
            return Vec::new();
        }
        let Some(terminal) = &self.terminal else {
            self.message = "No terminal is open".into();
            return Vec::new();
        };
        let Some(terminal) = terminal.id else {
            self.message = "The terminal is still starting".into();
            return Vec::new();
        };
        self.close_list();
        self.in_pane = true;
        self.ask_for_output(terminal)
    }

    fn ask_for_output(&mut self, terminal: TerminalId) -> Vec<Effect> {
        let effect = self.send(Call::Scrollback { terminal }, Waiting::Output);
        // Without a host, the pane keeps the last screen of the terminal.
        if self.ended.is_none() {
            self.cover = Some(Cover::Output);
            self.covers.output = Output::default();
        }
        vec![effect]
    }

    /// Shows the text, unless the user has returned to the shell in the meantime.
    pub(super) fn receive_output(&mut self, result: Result<Answer, Problem>) {
        if self.cover != Some(Cover::Output) || self.covers.output.text.is_some() {
            return;
        }
        match result {
            Ok(Answer::Text(text)) => {
                let mut text = Documentation::output(&text, &self.positions);
                let Extent { rows, cells, .. } = self.tool_extent();
                text.fit(cells, rows);
                text.scroll(self.covers.output.scrolled);
                self.covers.output.text = Some(text);
            }
            Ok(_) => self.close_documentation(),
            Err(problem) => {
                self.close_documentation();
                self.message = explain(&problem);
            }
        }
    }

    /// Handles the mouse wheel in the terminal. A turn upwards opens the output as text, and a turn
    /// downwards on its last page returns to the shell. Neither moves the keyboard focus.
    pub(super) fn scroll_terminal(&mut self, lines: isize) -> Vec<Effect> {
        if self.cover.is_none() {
            let has_lines = |terminal: &&Terminal| terminal.grid.scrollback == Scrollback::HasLines;
            let terminal = self.terminal.as_ref().filter(|_| lines < 0).filter(has_lines);
            let Some(terminal) = terminal.and_then(|terminal| terminal.id) else {
                return Vec::new();
            };
            let effects = self.ask_for_output(terminal);
            self.covers.output.scrolled = lines;
            return effects;
        }
        let Output { text, scrolled } = &mut self.covers.output;
        let returns = match text {
            Some(text) if text.is_at_end() && lines > 0 => true,
            Some(text) => {
                text.scroll(lines);
                false
            }
            None => {
                *scrolled = scrolled.saturating_add(lines);
                *scrolled > 0
            }
        };
        if returns {
            self.close_documentation();
            self.show_waiting();
        }
        Vec::new()
    }
}
