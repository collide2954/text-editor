//! The keys in `*git*` for a step that has stopped before its end, such as a merge with conflicts.

use text_editor_interface::text::plain_name;
use text_editor_protocol::{CommitContent, GitStep, Resumed, StepKind, StopAct, Stopped};

use super::step::LocalStep;
use super::{GitQuestion, named};
use crate::editor::prompts::Purpose;
use crate::editor::{Editor, Effect};

/// Returns the message after a step that has found conflicts.
pub(super) fn about_conflicts(kind: StepKind, paths: &[String]) -> String {
    let names = named(paths.iter().map(|path| plain_name(path)));
    let key = if kind == StepKind::Merge { "m m" } else { "r r" };
    format!("The {} has conflicts in {names}. Solve and stage them, then press {key}", kind.name())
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
        let commit = commit.map(|own| format!("{} {}", own.id, plain_name(&own.title)));
        let commit = commit.unwrap_or_else(|| "this commit".into());
        let about = match act {
            StopAct::Continue => format!("Finished {name}"),
            StopAct::Skip => format!("Skipped {commit}, and finished {name}"),
            StopAct::Abort => format!("Aborted {name}"),
        };
        let step = LocalStep { folder, step: GitStep::Resume { stopped, act }, about };
        let label = match act {
            StopAct::Continue => {
                return self.start_when_saved(&format!("Continue the {}", kind.name()), step);
            }
            StopAct::Skip => format!("Skip {commit}? The branch then lacks its changes. (y/n) "),
            StopAct::Abort if kind == StepKind::Merge => {
                format!("Abort {name}? This discards the solved conflicts. (y/n) ")
            }
            StopAct::Abort => {
                format!("Abort {name}? This discards all changes in tracked files. (y/n) ")
            }
        };
        self.ask(label, Purpose::Git(GitQuestion::Local(step)));
        Vec::new()
    }

    pub(super) fn finish_resumed(&mut self, own: LocalStep, done: Resumed) {
        let GitStep::Resume { stopped, .. } = &own.step else { return };
        self.git_view.undo = None;
        self.message = match done {
            Resumed::Finished => own.about,
            Resumed::Conflicts { paths } => about_conflicts(stopped.kind, &paths),
            Resumed::Stopped => {
                format!("The {} has stopped again. r r continues", stopped.kind.name())
            }
        };
    }
}
