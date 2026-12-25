use text_editor_protocol::FileId;

use crate::releases::Release;

/// A question that comes by itself. It waits in the line at the bottom without the keyboard, so
/// that no typed letter is an answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Question {
    /// A plugin wants to run a program.
    Run { plugin: String, name: String, program: String },
    /// The user runs a cell, and the plugin wants to run a program for it.
    RunCell {
        plugin: String,
        name: String,
        program: String,
        file: FileId,
        /// Where the cell was at this revision of the file.
        position: usize,
        revision: u64,
    },
    /// A file has a plugin that is not installed.
    Install { id: String, name: String },
    /// A plugin has a version after the old one.
    Update { release: Release, name: String, old: String },
}

impl Question {
    /// What the user reads, with the keys for a yes and a no.
    pub fn text(&self, yes: &str, no: &str) -> String {
        match self {
            Self::Run { name, program, .. } | Self::RunCell { name, program, .. } => {
                format!("The {name} plugin wants to run {program}. {yes} allows it, {no} does not.")
            }
            Self::Install { name, .. } => format!(
                "There is a plugin for {name}. {yes} downloads it from GitHub, {no} does not."
            ),
            Self::Update { release, name, old } => format!(
                "The {name} plugin {} can replace {old}. {yes} downloads it, {no} does not.",
                release.version
            ),
        }
    }

    /// What the user reads after a no.
    pub fn refusal(&self) -> String {
        match self {
            Self::Run { name, program, .. } | Self::RunCell { name, program, .. } => {
                format!("The {name} plugin does not run {program}")
            }
            Self::Install { name, .. } => {
                format!("The {name} plugin is not installed. install-plugin gets it later.")
            }
            Self::Update { name, old, .. } => format!("The {name} plugin stays at {old}"),
        }
    }
}
