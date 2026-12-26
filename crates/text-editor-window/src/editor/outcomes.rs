use text_editor_protocol::{ActionId, Answer, Call, FileChange, Problem};

use super::prompts::{Prompt, Purpose};
use super::{Editor, Effect, Lookup, Revisions, Waiting, explain, spaced};
use crate::diff::{DiffKind, DiffLine, Hunk, hunks};
use crate::file::Meeting;

/// Maximum number of lines of a diff. The pane shows fewer, and the number of the rest.
const LONGEST: usize = 1000;

/// The result of a code action before the user applies it. It is empty until the response arrives.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    /// The changes with the revisions that they refer to.
    pub changes: Option<(Vec<FileChange>, Revisions)>,
    /// The changes as a diff, or the reason why the action failed.
    pub lines: Vec<DiffLine>,
}

impl Editor {
    /// Requests the changes of the selected code action, unless an earlier request did.
    pub(super) fn ask_for_outcome(&mut self) -> Vec<Effect> {
        let Some((here, action)) = self.chosen_action() else { return Vec::new() };
        let Some(outcomes) = self.outcomes_mut() else { return Vec::new() };
        if outcomes.iter().any(|(known, _)| *known == action) {
            return Vec::new();
        }
        outcomes.push((action, Outcome::default()));
        let lookup = Lookup::Outcome { action, revisions: self.revisions() };
        vec![self.send(Call::Act { file: here.file, action }, Waiting::Lookup(lookup))]
    }

    pub(super) fn receive_outcome(
        &mut self,
        action: ActionId,
        revisions: Revisions,
        result: Result<Answer, Problem>,
    ) {
        let outcome = match result {
            Ok(Answer::Changes(changes)) => {
                let lines = self.diff(&changes, &revisions);
                Outcome { changes: Some((changes, revisions)), lines }
            }
            Ok(_) => return,
            Err(problem) => Outcome { changes: None, lines: vec![note(explain(&problem))] },
        };
        let mut outcomes = self.outcomes_mut().into_iter().flatten();
        if let Some((_, known)) = outcomes.find(|(known, _)| *known == action) {
            *known = outcome;
        }
    }

    const fn outcomes_mut(&mut self) -> Option<&mut Vec<(ActionId, Outcome)>> {
        match &mut self.prompt {
            Some(Prompt { purpose: Purpose::Act { outcomes, .. }, .. }) => Some(outcomes),
            _ => None,
        }
    }

    /// Returns the diff of a change across files, with the current file first. The text of a file
    /// that is not open is unknown, so the diff has only its path.
    fn diff(&self, changes: &[FileChange], revisions: &Revisions) -> Vec<DiffLine> {
        let own = self.file().path();
        let mut changes: Vec<_> = changes.iter().collect();
        changes.sort_by_key(|change| change.path != own);
        let mut lines = Vec::new();
        for FileChange { path, change } in changes {
            let Some(index) = self.with_path(path) else {
                let count = change.edits().len();
                let unit = if count == 1 { "change" } else { "changes" };
                lines.push(note(format!("{path}, {count} {unit}")));
                continue;
            };
            let file = &self.files[index];
            let change = file.today(change, self.revision_of(index, revisions), Meeting::Apart);
            let hunks = change.and_then(|change| hunks(&change, file.document.text()));
            for Hunk { line, old, new } in hunks.into_iter().flatten() {
                lines.push(note(format!("{}:{}", file.name(), line + 1)));
                let sides = [(DiffKind::Old, old), (DiffKind::New, new)];
                for (kind, side) in sides {
                    lines.extend(side.iter().map(|line| DiffLine { kind, text: spaced(line) }));
                }
            }
            if lines.len() > LONGEST {
                break;
            }
        }
        lines
    }
}

const fn note(text: String) -> DiffLine {
    DiffLine { kind: DiffKind::Note, text }
}
