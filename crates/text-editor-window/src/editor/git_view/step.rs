//! The steps in a repository that need no server, and the question about unsaved text before them.

use text_editor_interface::text::plain_name;
use text_editor_protocol::{Answer, Call, FileId, GitStep, Problem, StashStep, StopAct};

use super::{GitAct, GitCall, GitQuestion, named, offer};
use crate::editor::{Editor, Effect, Waiting};
use crate::file::File;
use crate::path;

/// A step in a repository that needs no server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalStep {
    pub(super) folder: String,
    pub(super) step: GitStep,
    /// The message after the step.
    pub(super) about: String,
}

impl LocalStep {
    /// Returns the start of the question about unsaved text, if the step changes files.
    fn verb(&self) -> Option<String> {
        match &self.step {
            GitStep::Switch(_) => Some("Switch".into()),
            GitStep::Stash(StashStep::Save { .. }) => Some("Stash the changes".into()),
            GitStep::Stash(StashStep::Apply { .. }) => Some("Apply the stash".into()),
            GitStep::Resume { stopped, act: StopAct::Continue } => {
                Some(format!("Continue the {}", stopped.kind.name()))
            }
            _ => None,
        }
    }
}

impl Editor {
    /// Runs a step. If it changes files and one in the repository has unsaved text, a question comes
    /// first.
    pub(super) fn start_when_saved(&mut self, step: LocalStep) -> Vec<Effect> {
        let Some((verb, unsaved)) = step.verb().zip(self.about_unsaved(&step.folder)) else {
            return self.start_local_step(step);
        };
        let start = format!("{unsaved}. {verb}");
        let help = "Saves the text before that.";
        let own = GitQuestion::SaveFirst(step.clone());
        let offers = vec![
            offer('s', "after a save", help, own),
            offer(
                'w',
                "without one",
                "The text stays unsaved in the editor.",
                GitQuestion::Local(step),
            ),
        ];
        self.prompt = Some(Self::with_options(&start, offers));
        Vec::new()
    }

    /// Returns a sentence about the files in a folder with unsaved text, or `None` without any.
    pub(super) fn about_unsaved(&self, folder: &str) -> Option<String> {
        let unsaved = self.unsaved_in(folder);
        let has = if unsaved.len() == 1 { "has" } else { "have" };
        let is_any = !unsaved.is_empty();
        let names = named(unsaved.into_iter().map(|(_, name)| name));
        is_any.then(|| format!("{names} {has} unsaved text"))
    }

    /// Returns the files with unsaved text in a folder, with their paths there.
    fn unsaved_in(&self, folder: &str) -> Vec<(FileId, String)> {
        let files = self.files.iter().filter(|file| file.is_modified());
        let own = |file: &File| Some((file.id()?, plain_name(path::inside(folder, file.path())?)));
        files.filter_map(own).collect()
    }

    /// Saves the files of the repository, and runs the step after the last one.
    pub(super) fn save_before(&mut self, step: LocalStep) -> Vec<Effect> {
        let files = self.unsaved_in(&step.folder);
        let is_changed = |id: FileId| {
            let index = self.index(id);
            index.is_some_and(|index| self.files[index].is_changed_on_disk())
        };
        if let Some((_, name)) = files.iter().find(|(id, _)| is_changed(*id)) {
            self.message = format!("{name} changed on disk. Save it on its own first");
            return Vec::new();
        }
        let files: Vec<_> = files.into_iter().map(|(id, _)| id).collect();
        if files.is_empty() {
            return self.start_local_step(step);
        }
        self.git_view.after_saves = Some((files.clone(), step));
        files.into_iter().flat_map(|file| self.save(file)).collect()
    }

    /// Runs the step that waits for the end of all saves. After a failed save, it does not run.
    pub(in crate::editor) fn step_after_save(&mut self, id: FileId, is_saved: bool) -> Vec<Effect> {
        let Some((files, _)) = &mut self.git_view.after_saves else { return Vec::new() };
        let Some(place) = files.iter().position(|file| *file == id) else { return Vec::new() };
        files.swap_remove(place);
        let is_last = files.is_empty();
        if is_saved && !is_last {
            return Vec::new();
        }
        let waiting = self.git_view.after_saves.take().filter(|_| is_saved);
        waiting.map_or_default(|(_, step)| self.start_local_step(step))
    }

    pub(super) fn start_local_step(&mut self, own: LocalStep) -> Vec<Effect> {
        let call = Call::Git { folder: own.folder.clone(), step: own.step.clone() };
        vec![self.send(call, Waiting::Git(GitCall::Local(own)))]
    }

    pub(super) fn receive_local_step(
        &mut self,
        own: LocalStep,
        result: Result<Answer, Problem>,
    ) -> Vec<Effect> {
        match result {
            Ok(Answer::Branched(done)) => self.finish_branch_step(own, done),
            Ok(Answer::Stashed(done)) => self.finish_stash_step(own, done),
            Ok(Answer::Resumed { done, kept }) => self.finish_resumed(own, done, kept),
            Ok(_) => {}
            Err(Problem::Outdated) => {
                let what = match own.step {
                    GitStep::Stash(_) => "stash",
                    GitStep::Resume { .. } => "repository",
                    _ => "branch",
                };
                self.message =
                    format!("The {what} is different now. Nothing has changed, try again");
            }
            Err(problem) => self.receive_failure(problem, GitAct::Local(own)),
        }
        self.refresh_status()
    }
}
