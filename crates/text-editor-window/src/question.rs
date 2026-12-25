use text_editor_protocol::Project;

use crate::path;
use crate::releases::Release;

/// A question that appears in the minibuffer without a prompt. It does not take the keyboard focus,
/// so that typed text never answers it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Question {
    /// Allows a plugin to run a program.
    Run { plugin: String, name: String, program: String },
    /// Trusts a project, for which a program waits.
    Trust { project: Project, program: String },
    /// Installs the plugin for an open file.
    Install { id: String, name: String },
    /// Updates a plugin from the version `old` to a newer release.
    Update { release: Release, name: String, old: String },
}

/// Returns the last part of the path of a project, or the whole path of a root folder.
fn name(Project { folder, .. }: &Project) -> &str {
    Some(path::name(folder)).filter(|name| !name.is_empty()).unwrap_or(folder)
}

impl Question {
    /// Whether an answer to one question also answers the other. The trust in a project includes
    /// all programs.
    pub fn is_same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Trust { project: one, .. }, Self::Trust { project: other, .. }) => one == other,
            _ => self == other,
        }
    }

    /// Returns the text of the question. `yes` and `no` are the keys that answer it.
    pub fn text(&self, yes: &str, no: &str) -> String {
        match self {
            Self::Run { name, program, .. } => {
                format!("Allow the {name} plugin to run {program}? {yes} for yes, {no} for no")
            }
            Self::Trust { project, .. } => {
                let kind = if project.has_subfolders { "project" } else { "files in" };
                format!("Trust the {kind} {}? {yes} for yes, {no} for no", name(project))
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
            Self::Trust { project, .. } => {
                format!("The folder {} is not trusted", name(project))
            }
            Self::Install { name, .. } => {
                format!("The {name} plugin is not installed. Run install-plugin to install it")
            }
            Self::Update { name, old, .. } => format!("The {name} plugin remains at {old}"),
        }
    }
}
