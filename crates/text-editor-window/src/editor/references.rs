use text_editor_protocol::{Answer, Call, Problem, Reference, Spot};

use super::prompts::{Prompt, Purpose};
use super::{Editor, Effect, Here, Lookup, Opening, Revisions, Waiting, explain};
use crate::path;

/// The references of a name, for a choice in a prompt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct References {
    pub here: Here,
    revisions: Revisions,
    /// Each reference with its file and line, as the list shows it.
    pub places: Vec<(String, Reference)>,
}

impl Editor {
    pub(super) fn ask_for_references(&mut self) -> Vec<Effect> {
        let Some(here) = self.here() else {
            self.message = "No file is open".into();
            return Vec::new();
        };
        let call = Call::References { file: here.file, position: here.position };
        let lookup = Lookup::References { here, revisions: self.revisions() };
        vec![self.send(call, Waiting::Lookup(lookup))]
    }

    /// Lists the references in the `*Completions*` pane. Those in the current file come first, and
    /// the one after the cursor is selected.
    pub(super) fn receive_references(
        &mut self,
        here: Here,
        revisions: Revisions,
        result: Result<Answer, Problem>,
    ) {
        if self.here() != Some(here) || self.prompt.is_some() {
            return;
        }
        let mut found = match result {
            Ok(Answer::References(found)) => found,
            Ok(_) => Vec::new(),
            Err(problem) => {
                self.message = explain(&problem);
                return;
            }
        };
        let own = self.file().path();
        found.sort_by_cached_key(|Reference { spot: Spot { path, position }, .. }| {
            (path != own, path.clone(), *position)
        });
        let name = self.file().name_at(here.position).unwrap_or(here.position..here.position);
        let is_here = |found: &Reference| {
            found.spot.path == own && (name.start..=name.end).contains(&found.spot.position)
        };
        if found.iter().all(is_here) {
            let has_own = !found.is_empty();
            self.message =
                if has_own { "No other references" } else { "No references found" }.into();
            return;
        }
        let next = found.iter().position(is_here).map_or(0, |own| (own + 1) % found.len());
        let folder = shared_folder(found.iter().map(|found| found.spot.path.as_str()));
        let named = |found: Reference| {
            let path = &found.spot.path;
            let path =
                folder.as_deref().and_then(|folder| path::inside(folder, path)).unwrap_or(path);
            (format!("{path}:{}", found.line + 1), found)
        };
        let places = found.into_iter().map(named).collect();
        let purpose = Purpose::Visit(References { here, revisions, places });
        self.prompt = Some(Prompt::new("Reference: ".into(), String::new(), purpose).with_pane());
        self.choose_at(next);
        self.file_mut().follows = true;
    }

    /// Jumps to a reference, and opens its file first if necessary.
    pub(super) fn visit(&mut self, purpose: Purpose, index: usize) -> Vec<Effect> {
        let Purpose::Visit(References { here, revisions, mut places }) = purpose else {
            return Vec::new();
        };
        let Spot { path, position } = places.swap_remove(index).1.spot;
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

/// Returns the innermost folder that contains every path.
fn shared_folder<'a>(mut paths: impl Iterator<Item = &'a str>) -> Option<String> {
    let first = path::folder(paths.next()?)?;
    let mut shared = first;
    for path in paths {
        while path::inside(shared, path).is_none() {
            shared = path::folder(shared)?;
        }
    }
    Some(shared.to_owned())
}
