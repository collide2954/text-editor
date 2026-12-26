use text_editor_protocol::Project;

use crate::journal::Owner;
use crate::path;
use crate::releases::Release;
use crate::screen::moves_text;

/// A question that appears in the minibuffer without a prompt. It does not take the keyboard focus,
/// so that typed text never answers it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Question {
    /// Allows a plugin to run programs.
    Run { plugin: String, name: String, programs: Vec<String> },
    /// Allows the code of a plugin to use parts of the system. `rights` are the names of them.
    Rights { plugin: String, name: String, rights: Vec<String> },
    /// Trusts a project, for which a program waits.
    Trust { project: Project, program: String },
    /// Installs the plugin for an open file.
    Install { id: String, name: String },
    /// Updates a plugin from the version `old` to a newer release.
    Update { release: Release, name: String, old: String },
    /// Opens the buffers with unsaved text from a window that has ended without a question.
    Recover { owners: Vec<Owner> },
}

/// Returns the path of a folder without line breaks and characters for the text direction, which
/// could make another path of it on the screen.
pub fn shown(folder: &str) -> String {
    folder.replace(moves_text, "\u{fffd}")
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

    /// Returns the ID of the plugin that needs the approval.
    pub fn plugin(&self) -> Option<&str> {
        match self {
            Self::Run { plugin, .. } | Self::Rights { plugin, .. } => Some(plugin),
            _ => None,
        }
    }

    /// Returns the text of the question. `yes` and `no` are the keys that answer it. A plugin that is
    /// not from a release has its file.
    pub fn text(&self, file: Option<&str>, yes: &str, no: &str) -> String {
        let source = file.map_or_default(|file| format!(" from {}", shown(path::name(file))));
        match self {
            Self::Run { name, programs, .. } => {
                let what = list(programs, "and");
                format!("Allow the {name} plugin{source} to run {what}? {yes} for yes, {no} for no")
            }
            Self::Rights { name, rights, .. } => {
                let what = list(rights, "and");
                format!("Allow the {name} plugin{source} to use {what}? {yes} for yes, {no} for no")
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
            Self::Recover { owners } => {
                let names: Vec<_> = owners.iter().map(|owner| shown(owner.name())).collect();
                let (names, have, them) = match &names[..] {
                    [name] => (name.clone(), "has", "it"),
                    [first, second] => (format!("{first} and {second}"), "have", "them"),
                    names => {
                        let first = names.first().map_or("", String::as_str);
                        (format!("{first} and {} other files", names.len() - 1), "have", "them")
                    }
                };
                format!(
                    "{names} {have} unsaved changes from an earlier session. Open {them}? \
                     {yes} for yes, {no} for no"
                )
            }
        }
    }

    /// Returns the message that is shown after the answer no.
    pub fn refusal(&self) -> String {
        match self {
            Self::Run { name, programs, .. } => {
                format!("The {name} plugin is not allowed to run {}", list(programs, "or"))
            }
            Self::Rights { name, rights, .. } => {
                format!("The {name} plugin is not allowed to use {}", list(rights, "or"))
            }
            Self::Trust { project, .. } => {
                format!("The folder {} is not trusted. Run trust-folder to trust it", name(project))
            }
            Self::Install { name, .. } => {
                format!("The {name} plugin is not installed. Run install-plugin to install it")
            }
            Self::Update { name, old, .. } => format!("The {name} plugin remains at {old}"),
            Self::Recover { .. } => {
                "The journal keeps the unsaved changes. Run recover-files to open them".into()
            }
        }
    }
}

/// Joins names for a sentence, with a word before the last one.
pub fn list(names: &[String], word: &str) -> String {
    match names {
        [before @ .., last] if !before.is_empty() => {
            format!("{} {word} {last}", before.join(", "))
        }
        _ => names.concat(),
    }
}
