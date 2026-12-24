use crate::releases::Release;

/// A question that comes by itself. It waits in the line at the bottom without the keyboard, so
/// that no typed letter is an answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Question {
    /// A plugin wants to run a program.
    Run { plugin: String, name: String, program: String },
    /// A file has a plugin that is not installed.
    Install { id: String, name: String },
    /// A plugin has a version after the old one.
    Update { release: Release, name: String, old: String },
}

impl Question {
    pub fn text(&self) -> String {
        match self {
            Self::Run { name, program, .. } => format!(
                "The {name} plugin wants to run {program}. C-c y allows it, C-c n does not."
            ),
            Self::Install { name, .. } => format!(
                "There is a plugin for {name}. C-c y downloads it from GitHub, C-c n does not."
            ),
            Self::Update { release, name, old } => format!(
                "The {name} plugin {} can replace {old}. C-c y downloads it, C-c n does not.",
                release.version
            ),
        }
    }

    /// What the user reads after a no.
    pub fn refusal(&self) -> String {
        match self {
            Self::Run { name, program, .. } => format!("The {name} plugin does not run {program}"),
            Self::Install { name, .. } => {
                format!("The {name} plugin is not installed. install-plugin gets it later.")
            }
            Self::Update { name, old, .. } => format!("The {name} plugin stays at {old}"),
        }
    }
}
