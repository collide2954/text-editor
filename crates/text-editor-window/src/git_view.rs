//! The buffers of the Git view: `*git*` with the changes of a repository, `*git log*` with its
//! commits, and `*commit*` with the message of the next one.

mod diff_pane;
mod lines;
mod log;
mod message;
mod status;

use std::ops::Range;

pub use diff_pane::DiffPane;
pub use lines::{shown_name, stash_name};
pub use log::Commits;
pub use message::Message;
pub use status::{Status, Target, Toggled};
use text_editor_text::Document;

use crate::colors::Colors;
use crate::differences::Differences;
use crate::mode::{self, ModeLine};
use crate::screen::{Row, View};

/// A buffer of the Git view.
#[derive(Clone, Debug)]
pub enum GitBuffer {
    Status(Box<Status>),
    Log(Box<Commits>),
    Message(Message),
}

impl GitBuffer {
    pub const fn name(&self) -> &'static str {
        match self {
            Self::Status(_) => "*git*",
            Self::Log(_) => "*git log*",
            Self::Message(_) => "*commit*",
        }
    }

    /// Returns the top folder of the repository.
    pub fn folder(&self) -> &str {
        match self {
            Self::Status(status) => &status.repository().folder,
            Self::Log(commits) => &commits.log().folder,
            Self::Message(message) => &message.folder,
        }
    }

    pub const fn status(&self) -> Option<&Status> {
        match self {
            Self::Status(status) => Some(status),
            Self::Log(_) | Self::Message(_) => None,
        }
    }

    pub const fn commits(&self) -> Option<&Commits> {
        match self {
            Self::Log(commits) => Some(commits),
            Self::Status(_) | Self::Message(_) => None,
        }
    }

    pub const fn message(&self) -> Option<&Message> {
        match self {
            Self::Status(_) | Self::Log(_) => None,
            Self::Message(message) => Some(message),
        }
    }

    /// Returns the room for the text in a window of this width.
    pub const fn room(&self, width: usize) -> usize {
        match self {
            Self::Log(commits) => commits.room(width),
            Self::Status(_) | Self::Message(_) => width,
        }
    }

    pub fn rows(
        &self,
        view: &View,
        lines: Range<usize>,
        document: &Document,
        width: usize,
    ) -> Vec<Row> {
        let (colors, differences) = (Colors::default(), Differences::default());
        let mut rows = view.rows(lines, document, &colors, &[], &differences);
        match self {
            Self::Status(status) => status.fill_rows(&mut rows, view),
            Self::Log(commits) => commits.fill_rows(&mut rows, view, width),
            Self::Message(_) => message::mark_long_title(&mut rows, view, document.text()),
        }
        rows
    }

    pub fn mode(&self, view: &View, document: &Document, is_changed: bool) -> ModeLine {
        let text = document.text();
        let (branch, language) = match self {
            Self::Status(status) => (status.repository().branch.clone(), "Git"),
            Self::Log(commits) => (commits.log().branch.clone(), "Git log"),
            Self::Message(message) => (message.branch.clone(), "Commit message"),
        };
        let place = text.place(document.selections().cursor());
        let place = self.message().map(|_| (place.line + 1, place.column + 1));
        let running = self.status().and_then(|status| status.running.clone());
        ModeLine {
            notes: running.into_iter().collect(),
            signs: mode::signs(false, self.message().is_none(), is_changed),
            state: mode::FileState { is_changed, ..mode::FileState::default() },
            name: self.name().to_owned(),
            part: view.part(text),
            place,
            branch,
            language: language.to_owned(),
            ..ModeLine::default()
        }
    }
}
