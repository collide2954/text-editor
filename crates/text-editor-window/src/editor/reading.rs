//! The read-only documents in the pane below the file.

use std::collections::BTreeMap;

use text_editor_text::{Document, Selection};

use super::output::Output;
use super::pane_view::PaneView;
use super::preview::Preview;
use super::prompts::Prompt;
use super::{Editor, Effect};
use crate::command::Command;
use crate::documentation::{Documentation, DocumentationPane};
use crate::file::File;
use crate::git_view::DiffPane;
use crate::panes::Extent;
use crate::screen::{Pane, View};

/// The read-only document that covers the terminal pane.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cover {
    Help,
    Completions,
    /// The description of a question about a project or a plugin. It opens without the keyboard focus.
    Trust,
    Preview,
    /// The changes below the message of a commit.
    Diff,
    /// A commit from `*git*` or `*git log*`.
    Commit,
    /// The output of the terminal as text. Until the host has sent it, the pane shows the terminal.
    Output,
    /// The view of a plugin with this number.
    View(u64),
}

/// The read-only documents that the pane below the file can show.
#[derive(Debug, Default)]
pub struct Covers {
    pub help: Option<Documentation>,
    /// The `*Completions*` buffer, from the last prompt that opened it.
    pub completions: Option<Documentation>,
    /// The `*trust*` buffer, until the question is answered.
    pub trust: Option<Documentation>,
    pub preview: Option<Preview>,
    /// The changes below the message of a commit, while its buffer is open.
    pub diff: Option<Box<DiffPane>>,
    pub commit: Option<Box<DiffPane>>,
    pub output: Output,
    /// The views of the plugins for this pane, by a number that no other open view has.
    pub views: BTreeMap<u64, PaneView>,
}

impl Covers {
    pub fn get(&self, cover: Cover) -> Option<&Documentation> {
        match cover {
            Cover::Help => self.help.as_ref(),
            Cover::Completions => self.completions.as_ref(),
            Cover::Trust => self.trust.as_ref(),
            Cover::Preview => self.preview.as_ref().map(|preview| &preview.text),
            Cover::Diff => self.diff.as_ref().map(|diff| &diff.text),
            Cover::Commit => self.commit.as_ref().map(|commit| &commit.text),
            Cover::Output => self.output.text.as_ref(),
            Cover::View(number) => self.views.get(&number).map(|own| &own.text),
        }
    }

    pub fn get_mut(&mut self, cover: Cover) -> Option<&mut Documentation> {
        match cover {
            Cover::Help => self.help.as_mut(),
            Cover::Completions => self.completions.as_mut(),
            Cover::Trust => self.trust.as_mut(),
            Cover::Preview => self.preview.as_mut().map(|preview| &mut preview.text),
            Cover::Diff => self.diff.as_mut().map(|diff| &mut diff.text),
            Cover::Commit => self.commit.as_mut().map(|commit| &mut commit.text),
            Cover::Output => self.output.text.as_mut(),
            Cover::View(number) => self.views.get_mut(&number).map(|own| &mut own.text),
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

    /// Returns the text that `copy` copies, for each cursor.
    pub(super) fn copied(&self) -> Vec<String> {
        let reading = self.covering().filter(|_| self.in_documentation());
        reading.map_or_else(|| self.document().copy(), Documentation::copy)
    }

    /// Whether the document with the keyboard focus has selected text. A line break of the wrapping
    /// is not text.
    pub(super) fn has_selection(&self) -> bool {
        let reading = self.covering().filter(|_| self.in_documentation());
        let file = || self.document().selections().clone();
        let selections = reading.map_or_else(file, Documentation::source_selections);
        !selections.iter().all(Selection::is_empty)
    }

    pub(super) fn read_in(&mut self, cover: Cover) {
        self.close_list();
        self.cover = Some(cover);
        self.fit_cover();
        self.in_pane = true;
        self.file_mut().follows = true;
    }

    pub(super) fn fit_cover(&mut self) {
        let Extent { rows, cells, .. } = self.tool_extent();
        if let Some(covering) = self.covering_mut() {
            covering.fit(cells, rows);
        }
    }

    /// Closes the pane with the document. `*help*`, `*Completions*` and the views of plugins are kept
    /// as buffers. The output of the terminal returns to the shell, which keeps the keyboard focus.
    pub(super) fn close_documentation(&mut self) {
        if self.in_documentation() {
            self.end_search();
        }
        if self.cover == Some(Cover::Diff) {
            self.hide_diff();
        }
        let is_output = self.cover == Some(Cover::Output);
        let pane = self.cover_pane(true);
        self.leaving =
            pane.filter(|_| !self.shows_terminal()).map(|pane| Pane::Documentation(Box::new(pane)));
        if self.cover == Some(Cover::Commit) {
            self.covers.commit = None;
        }
        self.cover = None;
        self.in_pane &= is_output && self.shows_terminal();
        if is_output {
            self.covers.output = Output::default();
        }
        self.file_mut().follows = true;
    }

    /// Closes the pane with the document, and deletes its buffer.
    pub(super) fn drop_documentation(&mut self) -> Vec<Effect> {
        let cover = self.cover;
        self.close_documentation();
        match cover {
            Some(Cover::Help) => self.covers.help = None,
            Some(Cover::Completions) => self.covers.completions = None,
            Some(Cover::View(number)) => return self.close_pane_view(number).into_iter().collect(),
            Some(Cover::Trust | Cover::Preview | Cover::Diff | Cover::Commit | Cover::Output)
            | None => {}
        }
        Vec::new()
    }

    /// Returns the visible part of the document that covers the terminal pane.
    pub(super) fn cover_pane(&self, is_active: bool) -> Option<DocumentationPane> {
        match self.covering_view() {
            Some(own) => Some(own.pane(is_active, &self.code.pictures)),
            None if self.cover == Some(Cover::Diff) => {
                Some(self.covers.diff.as_ref()?.pane(is_active))
            }
            None if self.cover == Some(Cover::Commit) => {
                Some(self.covers.commit.as_ref()?.pane(is_active))
            }
            None => Some(self.covering()?.pane(is_active)),
        }
    }

    pub(super) const fn in_documentation(&self) -> bool {
        self.in_pane && self.cover.is_some()
    }

    /// Scrolls the pane below the file. In the terminal, a turn of the mouse wheel upwards opens the
    /// output as text.
    pub fn scroll_pane(&mut self, lines: isize) -> Vec<Effect> {
        if self.prompt.as_ref().is_some_and(Prompt::has_pane) {
            self.scroll_completions(lines);
        } else if matches!(self.cover, None | Some(Cover::Output)) {
            return self.scroll_terminal(lines);
        } else if let Some(covering) = self.covering_mut() {
            covering.scroll(lines);
        }
        Vec::new()
    }

    /// Runs a command that the read-only document does not run like a file. Returns `None` if the
    /// command works as usual.
    pub(super) fn run_in_documentation(&mut self, command: Command) -> Option<Vec<Effect>> {
        if !self.in_documentation() {
            return None;
        }
        let reads = command.only_reads() || command == Command::Cancel;
        match command {
            _ if reads && self.covering().is_some() => return None,
            // The output of the terminal has not arrived yet.
            _ if reads => {}
            Command::NewLine if self.cover == Some(Cover::Output) => {
                return Some(self.open_link_here());
            }
            _ if command.works_on_text() => self.refuse(),
            _ => return None,
        }
        Some(Vec::new())
    }

    /// Shows the message for a key or a command that would change the read-only document.
    pub(super) fn refuse(&mut self) {
        let returns = self.cover == Some(Cover::Output) && self.terminal.is_some();
        let key = if returns { "return to the shell" } else { "close this pane" };
        self.message = format!("Press q to {key}, or C-x o to switch to the file");
    }
}
