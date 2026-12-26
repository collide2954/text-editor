use text_editor_protocol::{Call, Spot};

use super::prompts::{Prompt, Purpose};
use super::symbols::Query;
use super::{Editor, Effect, Here, Opening, Revisions, Waiting};
use crate::path;

/// A list of places for a choice in a prompt, such as the references of a name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Places {
    /// The cursor when the prompt opened.
    pub here: Here,
    pub revisions: Revisions,
    /// The word for one of the places in a message.
    pub noun: &'static str,
    pub list: Vec<Place>,
    /// The search of the language server for the input, unless the list is complete.
    pub query: Option<Query>,
}

/// A place as the list shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub name: String,
    pub detail: String,
    pub help: String,
    pub spot: Spot,
}

impl Editor {
    /// Lists places in the `*Completions*` pane and selects one of them.
    pub(super) fn list_places(&mut self, label: &str, places: Places, chosen: usize) {
        let purpose = Purpose::Visit(places);
        self.prompt = Some(Prompt::new(label.into(), String::new(), purpose).with_pane());
        self.choose_at(chosen);
        self.file_mut().follows = true;
    }

    /// Jumps to a place, and opens its file first if necessary.
    pub(super) fn visit(&mut self, purpose: Purpose, index: usize) -> Vec<Effect> {
        let Purpose::Visit(Places { here, revisions, mut list, .. }) = purpose else {
            return Vec::new();
        };
        let Spot { path, position } = list.swap_remove(index).spot;
        self.go_to_spot(here, &revisions, path, position)
    }

    /// Jumps to a position from a response of the language server, and opens its file first if
    /// necessary.
    pub(super) fn go_to_spot(
        &mut self,
        here: Here,
        revisions: &Revisions,
        path: String,
        position: usize,
    ) -> Vec<Effect> {
        let Some(index) = self.with_path(&path) else {
            let waiting = Waiting::Open(Opening::Definition { here, position });
            return vec![self.send(Call::Open { path }, waiting)];
        };
        self.jump(here, index, position, self.revision_of(index, revisions));
        Vec::new()
    }
}

/// Returns a line of a file as text, with the path relative to a folder if the folder contains it.
pub fn located(folder: Option<&str>, path: &str, line: usize) -> String {
    let inside = folder.and_then(|folder| path::inside(folder, path));
    format!("{}:{}", inside.unwrap_or(path), line + 1)
}
