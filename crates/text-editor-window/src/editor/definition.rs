use text_editor_protocol::{Answer, Call, FileId, Problem, Spot};
use text_editor_text::{Selection, Selections, Side};

use super::{Editor, Effect, Lookup, Opening, Waiting, explain};

/// The position of the cursor in a revision of a file. If two values are equal, neither the cursor
/// nor the document has changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Here {
    pub(super) file: FileId,
    pub(super) revision: u64,
    pub(super) position: usize,
}

/// The revision of each open file at the time of a request.
pub type Revisions = Vec<(FileId, u64)>;

impl Editor {
    pub(super) fn here(&self) -> Option<Here> {
        let file = self.file();
        Some(Here { file: file.id()?, revision: file.revision, position: file.cursor() })
    }

    pub(super) fn revisions(&self) -> Revisions {
        self.files.iter().filter_map(|file| Some((file.id()?, file.revision))).collect()
    }

    /// Returns the revision that the positions in a response refer to. It is 0, the version on the
    /// disk, for a file that was not open at the time of the request.
    pub(super) fn revision_of(&self, index: usize, revisions: &Revisions) -> u64 {
        let id = self.files[index].id();
        revisions.iter().find(|(file, _)| Some(*file) == id).map_or(0, |(_, revision)| *revision)
    }

    pub(super) fn define(&mut self) -> Vec<Effect> {
        let Some(here) = self.here() else {
            self.message = "No file is open".into();
            return Vec::new();
        };
        let call = Call::Define { file: here.file, position: here.position };
        let waiting = Waiting::Lookup(Lookup::Definition { here, revisions: self.revisions() });
        vec![self.send(call, waiting)]
    }

    pub(super) fn receive_definition(
        &mut self,
        here: Here,
        revisions: &Revisions,
        result: Result<Answer, Problem>,
    ) -> Vec<Effect> {
        if self.here() != Some(here) || self.prompt.is_some() {
            return Vec::new();
        }
        let spots = match result {
            Ok(Answer::Spots(spots)) => spots,
            Ok(_) => Vec::new(),
            Err(problem) => {
                self.message = explain(&problem);
                return Vec::new();
            }
        };
        let Some(Spot { path, position }) = spots.into_iter().next() else {
            self.message = "No definition found".into();
            return Vec::new();
        };
        let Some(index) = self.with_path(&path) else {
            let waiting = Waiting::Open(Opening::Definition { here, position });
            return vec![self.send(Call::Open { path }, waiting)];
        };
        self.jump(here, index, position, self.revision_of(index, revisions));
        Vec::new()
    }

    /// Jumps to a position that refers to an older revision of a file, and saves the current
    /// position for `go-back`.
    pub(super) fn jump(&mut self, here: Here, index: usize, position: usize, revision: u64) {
        if self.here() != Some(here) || self.prompt.is_some() {
            return;
        }
        match self.files[index].moved(position, revision, Side::After) {
            Some(position) => {
                self.back.push((here.file, here.position));
                self.go_to(index, position);
            }
            None => self.message = explain(&Problem::Outdated),
        }
    }

    pub(super) fn go_back(&mut self) {
        while let Some((file, position)) = self.back.pop() {
            if let Some(index) = self.index(file) {
                self.go_to(index, position);
                return;
            }
        }
        self.message = "No earlier position to go back to".into();
    }

    pub(super) fn go_to(&mut self, index: usize, position: usize) {
        self.show(index);
        self.tracker.glide();
        self.in_pane = false;
        let file = self.file_mut();
        file.document.select(&Selections::new(vec![Selection::cursor(position)]));
        file.view.approach(&file.document);
        file.follows = true;
    }
}
