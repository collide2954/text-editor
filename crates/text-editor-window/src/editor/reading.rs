//! The read-only documents in the pane below the file.

use text_editor_text::Document;

use super::Editor;
use super::preview::Preview;
use super::prompts::Prompt;
use crate::command::Command;
use crate::documentation::Documentation;
use crate::file::File;
use crate::screen::{Pane, View};

/// The read-only document that covers the terminal pane.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cover {
    Help,
    Completions,
    Preview,
}

/// The read-only documents that the pane below the file can show.
#[derive(Debug, Default)]
pub struct Covers {
    pub help: Option<Documentation>,
    /// The `*Completions*` buffer, from the last prompt that opened it.
    pub completions: Option<Documentation>,
    pub preview: Option<Preview>,
}

impl Covers {
    fn get(&self, cover: Cover) -> Option<&Documentation> {
        match cover {
            Cover::Help => self.help.as_ref(),
            Cover::Completions => self.completions.as_ref(),
            Cover::Preview => self.preview.as_ref().map(|preview| &preview.text),
        }
    }

    fn get_mut(&mut self, cover: Cover) -> Option<&mut Documentation> {
        match cover {
            Cover::Help => self.help.as_mut(),
            Cover::Completions => self.completions.as_mut(),
            Cover::Preview => self.preview.as_mut().map(|preview| &mut preview.text),
        }
    }
}

/// The document that the commands work on, and its view.
pub struct Focused<'a> {
    pub document: &'a mut Document,
    pub view: &'a mut View,
    /// Whether the next frame scrolls to the cursor.
    pub follows: &'a mut bool,
    /// Whether the mark is active, so that movements extend the selection.
    pub marking: &'a mut bool,
}

impl Editor {
    /// Returns the document that covers the terminal pane.
    pub(super) fn covering(&self) -> Option<&Documentation> {
        self.covers.get(self.cover?)
    }

    pub(super) fn covering_mut(&mut self) -> Option<&mut Documentation> {
        self.covers.get_mut(self.cover?)
    }

    /// Returns the document that the commands work on, and its view. This is the read-only document
    /// if its pane has the keyboard focus, or else the file.
    pub(super) fn focused(&mut self) -> Focused<'_> {
        let cover = self.cover.filter(|_| self.in_pane);
        if let Some(covering) = cover.and_then(|cover| self.covers.get_mut(cover)) {
            let Documentation { document, view, follows, marking, .. } = covering;
            Focused { document, view, follows, marking }
        } else {
            let File { document, view, follows, .. } = &mut self.files[self.current];
            Focused { document, view, follows, marking: &mut self.marking }
        }
    }

    /// Returns the text that `copy` copies.
    pub(super) fn copied(&self) -> String {
        let reading = self.covering().filter(|_| self.in_documentation());
        reading.map_or_else(|| self.document().copy(), Documentation::copy)
    }

    pub(super) fn read_in(&mut self, cover: Cover) {
        self.close_list();
        self.cover = Some(cover);
        let (height, width) = (self.pane_height(), self.size.1);
        if let Some(covering) = self.covering_mut() {
            covering.fit(width, height);
        }
        self.in_pane = true;
        self.file_mut().follows = true;
    }

    /// Closes the pane with the document. `*help*` and `*Completions*` are kept as buffers.
    pub(super) fn close_documentation(&mut self) {
        let pane = self.covering().map(|covering| covering.pane(true));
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
            Some(Cover::Help) => self.covers.help = None,
            Some(Cover::Completions) => self.covers.completions = None,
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
        if let Some(covering) = self.covering_mut() {
            covering.scroll(lines);
        }
    }

    /// Whether the read-only document has the keyboard focus and refuses a command, which needs a
    /// file.
    pub(super) const fn refuses(&self, command: Command) -> bool {
        self.in_documentation() && command.works_on_text() && !command.only_reads()
    }
}

pub const LEAVE: &str = "Press q to close this pane, or C-x o to switch to the file";
