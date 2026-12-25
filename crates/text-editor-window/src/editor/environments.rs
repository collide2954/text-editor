use text_editor_protocol::{Answer, Call, FileId, Problem};

use super::prompts::Purpose;
use super::{Editor, Effect, Prompt, Waiting, explain};

/// What a prompt offers in place of a folder, to take a choice back.
const AUTOMATIC: &str = "automatic";

/// The environments of a project, with the one that counts first.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Found {
    folders: Vec<String>,
    /// Whether the user has chosen the first one.
    is_chosen: bool,
}

/// An environment that a prompt offers, or none for the first one of the project.
#[derive(Clone, Debug)]
pub struct Offer {
    pub name: String,
    pub detail: &'static str,
    pub help: &'static str,
    pub folder: Option<String>,
}

impl Found {
    pub fn offers(&self, input: &str) -> Vec<Offer> {
        let folders = self.folders.iter().enumerate().map(|(place, folder)| Offer {
            name: folder.clone(),
            detail: if place == 0 { "in use" } else { "" },
            help: "",
            folder: Some(folder.clone()),
        });
        let automatic = self.is_chosen.then(|| Offer {
            name: AUTOMATIC.into(),
            detail: "",
            help: "Takes the first one of the project.",
            folder: None,
        });
        let mut offers: Vec<_> = folders.chain(automatic).collect();
        offers.retain(|offer| offer.name.contains(input));
        offers.sort_by_key(|offer| (offer.name != input, !offer.name.starts_with(input)));
        offers
    }
}

impl Editor {
    /// Asks the user at once, so that no key goes elsewhere, and the host for the choices.
    pub(super) fn ask_for_environment(&mut self) -> Vec<Effect> {
        let Some(file) = self.file().id() else {
            self.message = "No file is open".into();
            return Vec::new();
        };
        let purpose = Purpose::ChooseEnvironment { file, found: Found::default() };
        self.ask("Environment: ".into(), purpose);
        vec![self.send(Call::Environments { file }, Waiting::Environments { file })]
    }

    pub(super) fn receive_environments(&mut self, asked: FileId, result: Result<Answer, Problem>) {
        let Some(Prompt { label, purpose: Purpose::ChooseEnvironment { file, found }, .. }) =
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
                    *label = "No environment was found. Folder: ".into();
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
        vec![self.send(Call::UseEnvironment { file, folder }, Waiting::Environment)]
    }

    pub(super) fn receive_environment(&mut self, result: Result<Answer, Problem>) {
        self.message = match result {
            Ok(Answer::Environments { folders, .. }) => match folders.first() {
                Some(folder) => format!("The project uses {folder}"),
                None => "The project has no environment, so the programs of the path count".into(),
            },
            Ok(_) => return,
            Err(problem) => explain(&problem),
        };
    }
}
