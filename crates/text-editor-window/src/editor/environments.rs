use text_editor_protocol::{Answer, Call, FileId, Problem};

use super::prompts::Purpose;
use super::questions::Blocked;
use super::{Editor, Effect, Prompt, Waiting, explain};

/// The completion that removes the selection of the user.
const AUTOMATIC: &str = "automatic";

/// The environments of a project, in order of priority.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Found {
    folders: Vec<String>,
    /// Whether the user has selected the first one.
    is_chosen: bool,
}

/// A completion in the prompt of `select-environment`.
#[derive(Clone, Debug)]
pub struct Offer {
    pub name: String,
    pub detail: &'static str,
    pub help: &'static str,
    /// The folder of the environment, or `None` for the first one of the project.
    pub folder: Option<String>,
}

impl Found {
    /// Returns the completions that match the input, with the best match first.
    pub fn offers(&self, input: &str) -> Vec<Offer> {
        let folders = self.folders.iter().enumerate().map(|(index, folder)| Offer {
            name: folder.clone(),
            detail: if index == 0 { "in use" } else { "" },
            help: "",
            folder: Some(folder.clone()),
        });
        let automatic = self.is_chosen.then(|| Offer {
            name: AUTOMATIC.into(),
            detail: "",
            help: "The first environment of the project.",
            folder: None,
        });
        let mut offers: Vec<_> = folders.chain(automatic).collect();
        offers.retain(|offer| offer.name.contains(input));
        offers.sort_by_key(|offer| (offer.name != input, !offer.name.starts_with(input)));
        offers
    }
}

impl Editor {
    /// Opens the prompt of `select-environment` and requests the environments. The prompt opens
    /// before the response, so that no key goes to the file in the meantime.
    pub(super) fn ask_for_environment(&mut self) -> Vec<Effect> {
        let Some(file) = self.file().id() else {
            self.message = "No file is open".into();
            return Vec::new();
        };
        let purpose = Purpose::SelectEnvironment { file, found: Found::default() };
        self.ask("Environment: ".into(), purpose);
        vec![self.send(Call::Environments { file }, Waiting::Environments { file })]
    }

    pub(super) fn receive_environments(&mut self, asked: FileId, result: Result<Answer, Problem>) {
        let Some(Prompt { label, purpose: Purpose::SelectEnvironment { file, found }, .. }) =
            &mut self.prompt
        else {
            return;
        };
        if *file != asked {
            return;
        }
        match result {
            Ok(Answer::Environments { folders, is_chosen }) => {
                if folders.is_empty() {
                    *label = "No environment found. Folder: ".into();
                }
                *found = Found { folders, is_chosen };
            }
            Ok(_) => {}
            Err(problem) => {
                self.prompt = None;
                self.message = explain(&problem);
                self.show_late();
                self.ask_next();
            }
        }
    }

    pub(super) fn use_environment(&mut self, file: FileId, folder: Option<String>) -> Vec<Effect> {
        let call = Call::UseEnvironment { file, folder: folder.clone() };
        vec![self.send(call, Waiting::Environment { file, folder })]
    }

    pub(super) fn receive_environment(
        &mut self,
        file: FileId,
        folder: Option<String>,
        result: Result<Answer, Problem>,
    ) {
        match result {
            Ok(Answer::Environments { folders, .. }) => {
                self.message = match folders.first() {
                    Some(folder) => format!("The project uses the environment {folder}"),
                    None => "No environment in the project, so it uses the programs in PATH".into(),
                };
            }
            Ok(_) => {}
            Err(problem) => self.receive_refusal(problem, Blocked::Environment { file, folder }),
        }
    }
}
