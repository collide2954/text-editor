use std::hash::{BuildHasher, RandomState};

use text_editor_protocol::{Answer, Call, FileChange, FileId, Problem};
use text_editor_text::{Change, Shared, Side};

use super::prompts::{Prompt, Purpose};
use super::{Editor, Effect, Here, Opening, Revisions, Waiting, explain};
use crate::file::Meeting;
use crate::question::list;

/// The largest number of names in a message about the files that keep their text.
const MOST_NAMES: usize = 3;

/// The largest number of files that store the names of each other for the undo.
const MOST_KNOWN: usize = 100;

/// A change to one or more files that the language server computes.
#[derive(Clone, Debug)]
pub enum Rewrite {
    /// A rename, with the old name.
    Name(String),
    /// A code action, with its title.
    Action(String),
}

/// The progress of a change across files.
#[derive(Debug, Default)]
pub struct Rewriting {
    files: usize,
    /// The number of `files` that already had unsaved changes.
    unsaved: usize,
    /// The number of files that the host has yet to open.
    opening: usize,
    missed: Vec<String>,
    parts: Vec<Part>,
}

/// One file of a change across files, with its undo step.
#[derive(Debug)]
struct Part {
    file: FileId,
    name: String,
    step: usize,
}

impl Editor {
    pub(super) fn ask_for_name(&mut self) {
        let file = self.file();
        let (Some(here), Some(range)) = (self.here(), file.name_at(file.cursor())) else {
            self.message = "The cursor is not on a name".into();
            return;
        };
        let old = file.document.text().slice(range);
        let (label, input) = (format!("Rename {old} to: "), old.clone());
        self.prompt = Some(Prompt::new(label, input, Purpose::Rename { here, old }));
    }

    pub(super) fn rename(&mut self, here: Here, old: String, new: String) -> Vec<Effect> {
        let Some(index) = self.index(here.file).filter(|_| new != old) else { return Vec::new() };
        let position = self.files[index].moved(here.position, here.revision, Side::After);
        let Some(position) = position else { return Vec::new() };
        let call = Call::Rename { file: here.file, position, name: new };
        let rewrite = Rewrite::Name(old);
        let waiting = Waiting::Changes { rewrite, revisions: self.revisions() };
        vec![self.send(call, waiting)]
    }

    pub(super) fn receive_changes(
        &mut self,
        rewrite: &Rewrite,
        revisions: &Revisions,
        result: Result<Answer, Problem>,
    ) -> Vec<Effect> {
        let changes = match result {
            Ok(Answer::Changes(changes)) => changes,
            Ok(_) => Vec::new(),
            Err(problem) => {
                self.message = explain(&problem);
                return Vec::new();
            }
        };
        let mut effects = Vec::new();
        for FileChange { path, change } in changes {
            if let Some(index) = self.with_path(&path) {
                let revision = self.revision_of(index, revisions);
                effects.extend(self.rewrite(index, &change, revision, rewrite));
            } else {
                self.rewriting.opening += 1;
                let rewrite = rewrite.clone();
                let opening = Opening::Rewrite { path: path.clone(), change, rewrite };
                effects.push(self.send(Call::Open { path }, Waiting::Open(opening)));
            }
        }
        self.tell_rewrite(rewrite);
        effects
    }

    /// Applies a change to a file that was opened for it.
    pub(super) fn rewrite_opened(
        &mut self,
        index: usize,
        change: &Change,
        rewrite: &Rewrite,
    ) -> Vec<Effect> {
        self.rewriting.opening = self.rewriting.opening.saturating_sub(1);
        let effects = self.rewrite(index, change, 0, rewrite);
        self.tell_rewrite(rewrite);
        effects
    }

    pub(super) fn rewrite_missed(&mut self, path: &str, rewrite: &Rewrite) {
        self.rewriting.opening = self.rewriting.opening.saturating_sub(1);
        self.rewriting.missed.push(path.rsplit(['/', '\\']).next().unwrap_or(path).to_owned());
        self.tell_rewrite(rewrite);
    }

    /// Applies a change to a file. For a rename, the old name must still be at each position.
    fn rewrite(
        &mut self,
        index: usize,
        change: &Change,
        revision: u64,
        rewrite: &Rewrite,
    ) -> Vec<Effect> {
        let file = &self.files[index];
        let text = file.document.text();
        let change = file.today(change, revision, Meeting::Apart).filter(|change| {
            let mut ranges = change.edits().iter().map(|edit| edit.range.clone());
            match rewrite {
                Rewrite::Name(old) => {
                    ranges.all(|range| range.is_empty() || text.slice(range).contains(old))
                }
                Rewrite::Action(_) => true,
            }
        });
        let Some(change) = change else {
            self.rewriting.missed.push(file.name().to_owned());
            return Vec::new();
        };
        self.rewriting.files += 1;
        self.rewriting.unsaved += usize::from(file.is_modified());
        let before = self.files[index].document.seal_step();
        let effects = self.change(index, &change, None);
        let file = &mut self.files[index];
        let step = file.document.seal_step();
        let name = file.name().to_owned();
        let part = file.id().filter(|_| step != before).map(|file| Part { file, name, step });
        self.rewriting.parts.extend(part);
        effects
    }

    /// Undoes or redoes a change across files in its other files too, after the undo or the redo in the
    /// current one. `old` is the undo step from before. A file with later changes stays as it is.
    pub(super) fn follow_in_other_files(&mut self, old: usize) -> Vec<Effect> {
        let document = &self.file().document;
        let is_undo = document.step() < old;
        let Some(Shared { change, count: all, own, names }) = document.shared_from(old).cloned()
        else {
            return Vec::new();
        };
        let (mut count, mut left, mut effects) = (1, Vec::new(), Vec::new());
        // A file that is not open keeps its text.
        let mut is_open = vec![false; all];
        is_open[own] = true;
        let current = self.current;
        for index in (0..self.files.len()).filter(|index| *index != current) {
            let document = &mut self.files[index].document;
            let Some(([before, after], shared)) = document.steps_of(change) else { continue };
            let (from, to) = if is_undo { (after, before) } else { (before, after) };
            let own = shared.own;
            let Some(is_open) = is_open.get_mut(own) else { continue };
            *is_open = true;
            if document.step() == from {
                let changes = document.follow_to(to);
                effects.extend(self.changed_in(index, changes));
                effects.extend(self.follow_disk_again(index));
                count += 1;
            } else if document.has_step(after) == is_undo {
                left.push(own);
            }
        }
        left.extend((0..all).filter(|own| !is_open[*own]));
        left.sort_unstable();
        if count > 1 || !left.is_empty() {
            let verb = if is_undo { "Undone" } else { "Redone" };
            let files = if count == 1 { "1 file".into() } else { format!("{count} files") };
            let named: Vec<_> = left.iter().filter_map(|own| names.get(*own).cloned()).collect();
            let but = match left.len() {
                0 => String::new(),
                1..=MOST_NAMES if named.len() == left.len() => {
                    format!(", but not in {}", list(&named, "and"))
                }
                1 => ", but not in 1 other file".into(),
                more => format!(", but not in {more} other files"),
            };
            self.message = format!("{verb} in {files}{but}");
        }
        effects
    }

    /// Notes in each file which other files belong to the change, for its undo.
    fn share(&mut self, parts: &[Part]) {
        let change = RandomState::new().hash_one(std::process::id());
        let known = if parts.len() > MOST_KNOWN { &[] } else { parts };
        let names: Vec<_> = known.iter().map(|part| part.name.clone()).collect();
        for (own, part) in parts.iter().enumerate() {
            if let Some(index) = self.index(part.file) {
                let shared = Shared { change, count: parts.len(), own, names: names.clone() };
                self.files[index].document.share_step(part.step, shared);
            }
        }
    }

    /// Shows the result of a change after the host has opened every file.
    fn tell_rewrite(&mut self, rewrite: &Rewrite) {
        if self.rewriting.opening > 0 {
            return;
        }
        let Rewriting { files, unsaved, missed, parts, .. } = std::mem::take(&mut self.rewriting);
        if parts.len() > 1 {
            self.share(&parts);
        }
        let done = match (rewrite, files) {
            (Rewrite::Name(_), 0) => "Nothing was renamed".into(),
            (Rewrite::Name(_), 1) => "Renamed in 1 file".into(),
            (Rewrite::Name(_), _) => format!("Renamed in {files} files"),
            (Rewrite::Action(_), 0) => "Nothing was changed".into(),
            (Rewrite::Action(title), 1) => format!("Applied: {title}"),
            (Rewrite::Action(title), _) => format!("Applied in {files} files: {title}"),
        };
        let before = match unsaved {
            // An action in the current file is as visible as typing.
            _ if matches!(rewrite, Rewrite::Action(_)) && files < 2 => String::new(),
            0 => String::new(),
            _ => format!(", {unsaved} with earlier unsaved changes"),
        };
        let but = match missed.as_slice() {
            [] => String::new(),
            _ => format!(". Could not change {}", missed.join(", ")),
        };
        self.message = done + &before + &but;
    }
}
