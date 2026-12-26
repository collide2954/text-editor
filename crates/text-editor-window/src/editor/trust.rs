use text_editor_protocol::{Call, Project};

use super::prompts::{Prompt, Purpose};
use super::{Cover, Editor, Effect, Waiting};
use crate::documentation::Documentation;
use crate::path;
use crate::question::{Question, shown};

impl Editor {
    /// Opens the `*trust*` pane for a question about a project or a plugin, and closes it after the answer. The
    /// pane does not open while another pane has the keyboard focus, because it would take the keys.
    /// If the user closes it, it stays closed.
    pub(super) fn follow_trust(&mut self) {
        let text = match self.asking.front() {
            Some(Question::Trust { project, program }) => {
                Some(Documentation::trust(project, program))
            }
            Some(Question::Rights { name, rights, .. }) => {
                Some(Documentation::rights(name, rights))
            }
            _ => None,
        };
        let is_shown = match (&text, &self.covers.trust) {
            (Some(new), Some(old)) => new.is_same(old),
            (None, None) => true,
            _ => false,
        };
        if is_shown {
            return;
        }
        if self.cover == Some(Cover::Trust) {
            self.close_documentation();
        }
        self.covers.trust = None;
        if text.is_some() && !self.in_pane {
            self.covers.trust = text;
            self.cover = Some(Cover::Trust);
            self.leaving = None;
            self.file_mut().follows = true;
        }
    }

    pub(super) fn trust(&mut self, project: Project, is_typed: bool) -> Effect {
        let waiting = Waiting::Trust { has_subfolders: project.has_subfolders, is_typed };
        self.send(Call::Trust { project }, waiting)
    }

    /// Opens the prompt of `trust-folder`. Its input starts with the project of the file, if the
    /// user has not trusted it, or else with the folder of the file.
    pub(super) fn ask_for_trusted_folder(&mut self) -> Vec<Effect> {
        let here = self.file().path();
        let mut questions = self.asking.iter().chain(&self.refused);
        let around = questions.find_map(|question| match question {
            Question::Trust { project, .. } => {
                path::inside(&project.folder, here).map(|_| path::join(&project.folder, ""))
            }
            _ => None,
        });
        let label = "Trust folder: ";
        let Some(folder) = around else { return self.ask_in_folder(label, Purpose::TrustFolder) };
        self.prompt = Some(Prompt::new(label.into(), folder, Purpose::TrustFolder));
        self.ask_for_names()
    }

    pub(super) fn trust_typed(&mut self, typed: &str) -> Vec<Effect> {
        let folder = path::from_prompt(self.folder(), typed);
        vec![self.trust(Project { folder, has_subfolders: true }, true)]
    }

    /// Removes the questions about the folder, and runs the action that one of them has blocked.
    pub(super) fn receive_trust(
        &mut self,
        folder: String,
        has_subfolders: bool,
        is_typed: bool,
    ) -> Vec<Effect> {
        if is_typed {
            self.message = format!("Trusted {} and its subfolders", shown(&folder));
        }
        let trusted = Project { folder, has_subfolders };
        let is_answered = |question: &Question| match question {
            Question::Trust { project, .. } if has_subfolders => {
                path::inside(&trusted.folder, &project.folder).is_some()
            }
            Question::Trust { project, .. } => *project == trusted,
            _ => false,
        };
        self.refused.retain(|question| !is_answered(question));
        let asked = std::mem::take(&mut self.asking);
        let (answered, others): (Vec<_>, Vec<_>) = asked.into_iter().partition(is_answered);
        self.asking = others.into();
        answered.iter().flat_map(|question| self.unblock(question)).collect()
    }
}
