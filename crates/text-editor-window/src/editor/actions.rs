use text_editor_protocol::{ActionId, ActionKind, Answer, Call, Problem};

use super::prompts::{Prompt, Purpose};
use super::rename::Rewrite;
use super::{Editor, Effect, Here, Lookup, Waiting, explain};

impl Editor {
    /// Requests the code actions for the selection, or for the cursor.
    pub(super) fn ask_for_actions(&mut self, only_fixes: bool) -> Vec<Effect> {
        let Some(here) = self.here() else {
            self.message = "No file is open".into();
            return Vec::new();
        };
        let range = self.file().document.selections().primary().range();
        let call = Call::Actions { file: here.file, range };
        vec![self.send(call, Waiting::Lookup(Lookup::Actions { here, only_fixes }))]
    }

    /// Lists the code actions in the `*Completions*` pane, because their titles are not known
    /// before. A single one is only in the minibuffer.
    ///
    /// With `only_fixes`, a single fix is applied at once.
    pub(super) fn receive_actions(
        &mut self,
        here: Here,
        only_fixes: bool,
        result: Result<Answer, Problem>,
    ) -> Vec<Effect> {
        if self.here() != Some(here) || self.prompt.is_some() {
            return Vec::new();
        }
        let mut actions = match result {
            Ok(Answer::Actions(actions)) => actions,
            Ok(_) => Vec::new(),
            Err(problem) => {
                self.message = explain(&problem);
                return Vec::new();
            }
        };
        if only_fixes {
            actions.retain(|action| action.kind == ActionKind::Fix);
        }
        match actions.as_mut_slice() {
            [] if only_fixes => self.message = "No fix here".into(),
            [] => self.message = "No code actions here".into(),
            [fix] if only_fixes => {
                let title = std::mem::take(&mut fix.title);
                return vec![self.act(here, fix.id, title)];
            }
            _ => {
                let has_pane = actions.len() > 1;
                let purpose = Purpose::Act { here, actions };
                let prompt = Prompt::new("Action: ".into(), String::new(), purpose);
                self.prompt = Some(if has_pane { prompt.with_pane() } else { prompt });
                self.file_mut().follows = true;
            }
        }
        Vec::new()
    }

    pub(super) fn act(&mut self, here: Here, action: ActionId, title: String) -> Effect {
        let call = Call::Act { file: here.file, action };
        let rewrite = Rewrite::Action(title);
        self.send(call, Waiting::Changes { rewrite, revisions: self.revisions() })
    }
}
