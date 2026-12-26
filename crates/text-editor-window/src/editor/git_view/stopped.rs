//! The keys in `*git*` for a step that has stopped before its end, such as a merge with conflicts.

use text_editor_interface::text::plain_name;
use text_editor_protocol::{CommitContent, Discard, GitStep, Resumed, StepKind, StopAct, Stopped};

use super::step::LocalStep;
use super::undo::Undo;
use super::{GitQuestion, named};
use crate::editor::prompts::Purpose;
use crate::editor::{Editor, Effect};

/// Returns the message after a step that has found conflicts.
pub(super) fn about_conflicts(kind: StepKind, paths: &[String]) -> String {
    format!("{}. {}", conflicts_in(kind, paths), solve(kind))
}

fn conflicts_in(kind: StepKind, paths: &[String]) -> String {
    let names = named(paths.iter().map(|path| plain_name(path)));
    format!("The {} has conflicts in {names}", kind.name())
}

fn solve(kind: StepKind) -> String {
    let key = if kind == StepKind::Merge { "m m" } else { "r r" };
    format!("Solve and stage them, then press {key}")
}

/// Returns the name of a step for a sentence, such as `the merge of topic`.
fn name_of(own: &Stopped) -> String {
    let name = own.kind.name();
    let other = own.other.as_deref().map(plain_name);
    let branch = own.branch.as_deref().map(plain_name);
    match (own.kind, other, branch) {
        (StepKind::Merge, Some(other), _) => format!("the {name} of {other}"),
        (_, Some(other), Some(branch)) => format!("the {name} of {branch} onto {other}"),
        _ => format!("the {name}"),
    }
}

impl Editor {
    /// Continues the stopped step, with or without its current commit, or aborts it.
    pub(super) fn resume(&mut self, act: StopAct) -> Vec<Effect> {
        let Some(repository) = self.status().map(super::Status::repository) else {
            return Vec::new();
        };
        let Some(stopped) = repository.stopped.clone() else {
            self.message = "No merge and no rebase waits here".into();
            return Vec::new();
        };
        let folder = repository.folder.clone();
        let at_risk = named(repository.at_risk.iter().map(|path| plain_name(path)));
        let (kind, name) = (stopped.kind, name_of(&stopped));
        if kind == StepKind::Merge {
            match act {
                // A merge ends with a commit.
                StopAct::Continue => return self.ask_for_draft(CommitContent::Staged),
                StopAct::Skip => {
                    self.message = "A merge cannot skip a commit. m a aborts it".into();
                    return Vec::new();
                }
                StopAct::Abort => {}
            }
        }
        let commit = stopped.commit.as_ref();
        let id = commit.map_or_else(|| "the commit".into(), |own| own.id.clone());
        let title = commit.map_or_default(|own| format!(" {}", plain_name(&own.title)));
        let about = match act {
            StopAct::Continue => format!("Finished {name}"),
            StopAct::Skip => format!("Skipped {id} and finished the {}", kind.name()),
            StopAct::Abort => format!("Aborted {name}"),
        };
        let step = LocalStep { folder, step: GitStep::Resume { stopped, act }, about };
        let label = match act {
            StopAct::Continue => {
                return self.start_when_saved(&format!("Continue the {}", kind.name()), step);
            }
            StopAct::Skip if at_risk.is_empty() => {
                format!("Skip {id}{title}? The branch then lacks its changes. (y/n) ")
            }
            StopAct::Abort if at_risk.is_empty() => format!("Abort {name}? (y/n) "),
            // The view shows the names of the branches and the title.
            StopAct::Skip => format!("Skip {id} and discard the changes in {at_risk}? (y/n) "),
            StopAct::Abort => {
                format!("Abort the {} and discard the changes in {at_risk}? (y/n) ", kind.name())
            }
        };
        self.ask(label, Purpose::Git(GitQuestion::Local(step)));
        Vec::new()
    }

    /// Shows the result of an act on a stopped step. `kept` is the copy of the discarded changes.
    pub(super) fn finish_resumed(&mut self, own: LocalStep, done: Resumed, kept: Option<Discard>) {
        let LocalStep { folder, step: GitStep::Resume { stopped, .. }, about } = own else {
            return;
        };
        let (message, next) = match done {
            Resumed::Finished => (about, String::new()),
            Resumed::Conflicts { paths } => {
                (conflicts_in(stopped.kind, &paths), solve(stopped.kind))
            }
            Resumed::Stopped => {
                let message = format!("The {} has stopped again", stopped.kind.name());
                (message, "r r continues".into())
            }
        };
        // The view shows the keys for the next step, but not this one.
        let next = if kept.is_some() { "C-/ brings the old text back".into() } else { next };
        self.message = if next.is_empty() { message } else { format!("{message}. {next}") };
        let undo = |Discard { id, paths, .. }| Undo::Discard { folder, id, paths };
        self.git_view.undo = kept.map(undo);
    }
}
