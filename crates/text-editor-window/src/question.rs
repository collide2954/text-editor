use crate::releases::Release;

/// A question that appears in the minibuffer without a prompt. It does not take the keyboard focus,
/// so that typed text never answers it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Question {
    /// Allows a plugin to run a program.
    Run { plugin: String, name: String, program: String },
    /// Installs the plugin for an open file.
    Install { id: String, name: String },
    /// Updates a plugin from the version `old` to a newer release.
    Update { release: Release, name: String, old: String },
}

impl Question {
    /// Returns the text of the question. `yes` and `no` are the keys that answer it.
    pub fn text(&self, yes: &str, no: &str) -> String {
        match self {
            Self::Run { name, program, .. } => {
                format!("Allow the {name} plugin to run {program}? {yes} for yes, {no} for no")
            }
            Self::Install { name, .. } => format!(
                "Download and install the {name} plugin from GitHub? {yes} for yes, {no} for no"
            ),
            Self::Update { release, name, old } => format!(
                "Update the {name} plugin from {old} to {}? {yes} for yes, {no} for no",
                release.version
            ),
        }
    }

    /// Returns the message that is shown after the answer no.
    pub fn refusal(&self) -> String {
        match self {
            Self::Run { name, program, .. } => {
                format!("The {name} plugin is not allowed to run {program}")
            }
            Self::Install { name, .. } => {
                format!("The {name} plugin is not installed. Run install-plugin to install it")
            }
            Self::Update { name, old, .. } => format!("The {name} plugin remains at {old}"),
        }
    }
}
