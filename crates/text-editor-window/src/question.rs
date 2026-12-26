use text_editor_protocol::Project;

use crate::path;
use crate::releases::Release;

/// A question that appears in the minibuffer without a prompt. It does not take the keyboard focus,
/// so that typed text never answers it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Question {
    /// Allows a plugin to run programs.
    Run { plugin: String, name: String, programs: Vec<String> },
    /// Trusts a project, for which a program waits.
    Trust { project: Project, program: String },
    /// Installs the plugin for an open file.
    Install { id: String, name: String },
    /// Updates a plugin from the version `old` to a newer release.
    Update { release: Release, name: String, old: String },
}

/// Returns the path of a folder without line breaks and characters for the text direction, which
/// could make another path of it on the screen.
pub fn shown(folder: &str) -> String {
    let moves = |character: char| {
        character.is_control()
            || matches!(character, '\u{200e}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
    };
    folder.replace(moves, "\u{fffd}")
}

/// Returns the last part of the path of a project, or the whole path of a root folder.
fn name(Project { folder, .. }: &Project) -> String {
    shown(Some(path::name(folder)).filter(|name| !name.is_empty()).unwrap_or(folder))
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
            Self::Run { name, programs, .. } => {
                let programs = list(programs, "and");
                format!("Allow the {name} plugin to run {programs}? {yes} for yes, {no} for no")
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
            Self::Run { name, programs, .. } => {
                format!("The {name} plugin is not allowed to run {}", list(programs, "or"))
            }
            Self::Trust { project, .. } => {
                format!("The folder {} is not trusted. Run trust-folder to trust it", name(project))
            }
            Self::Install { name, .. } => {
                format!("The {name} plugin is not installed. Run install-plugin to install it")
            }
            Self::Update { name, old, .. } => format!("The {name} plugin remains at {old}"),
        }
    }
}

/// Joins names for a sentence, with a word before the last one.
fn list(names: &[String], word: &str) -> String {
    match names {
        [before @ .., last] if !before.is_empty() => {
            format!("{} {word} {last}", before.join(", "))
        }
        _ => names.concat(),
    }
}
