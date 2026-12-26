use text_editor_protocol::{Answer, Call, Problem};

use super::prompts::{Prompt, Purpose};
use super::rename::Rewrite;
use super::{Editor, Effect, Here, Lookup, Waiting, explain};

impl Editor {
    /// Requests the code actions for the selection, or for the cursor.
    pub(super) fn ask_for_actions(&mut self) -> Vec<Effect> {
        let Some(here) = self.here() else {
            self.message = "No file is open".into();
            return Vec::new();
        };
        let range = self.file().document.selections().primary().range();
        vec![
            self.send(
                Call::Actions { file: here.file, range },
                Waiting::Lookup(Lookup::Actions(here)),
            ),
        ]
    }

    /// Lists the code actions in the `*Completions*` pane, because their titles are not known
    /// before. A single one is only in the minibuffer.
    pub(super) fn receive_actions(&mut self, here: Here, result: Result<Answer, Problem>) {
        if self.here() != Some(here) || self.prompt.is_some() {
            return;
        }
        match result {
            Ok(Answer::Actions { list, actions }) if !actions.is_empty() => {
                let has_pane = actions.len() > 1;
                let purpose = Purpose::Act { here, list, actions };
                let prompt = Prompt::new("Action: ".into(), String::new(), purpose);
                self.prompt = Some(if has_pane { prompt.with_pane() } else { prompt });
                self.file_mut().follows = true;
            }
            Ok(_) => self.message = "No code actions here".into(),
            Err(problem) => self.message = explain(&problem),
        }
    }

    pub(super) fn act(&mut self, here: Here, list: u64, action: usize, title: String) -> Effect {
        let call = Call::Act { file: here.file, list, action };
        let rewrite = Rewrite::Action(title);
        self.send(call, Waiting::Changes { rewrite, revisions: self.revisions() })
    }
}
