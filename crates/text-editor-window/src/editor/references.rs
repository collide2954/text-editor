use text_editor_protocol::{Answer, Call, Problem, Reference, Spot};

use super::places::{Place, Places, located};
use super::{Editor, Effect, Here, Lookup, Revisions, Waiting, explain};
use crate::path;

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
        let place = |Reference { spot, line, text }| Place {
            name: located(folder.as_deref(), &spot.path, line),
            detail: text,
            help: String::new(),
            spot,
        };
        let list = found.into_iter().map(place).collect();
        let places = Places { here, revisions, noun: "reference", list, query: None };
        self.list_places("Reference: ", places, next);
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
