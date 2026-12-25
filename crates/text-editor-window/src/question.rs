use crate::releases::Release;

/// A question that comes by itself. It waits in the line at the bottom without the keyboard, so
/// that no typed letter is an answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Question {
    /// A plugin wants to run programs.
    Run { plugin: String, name: String, programs: Vec<String> },
    /// A file has a plugin that is not installed.
    Install { id: String, name: String },
    /// A plugin has a version after the old one.
    Update { release: Release, name: String, old: String },
}

impl Question {
    /// What the user reads, with the keys for a yes and a no.
    pub fn text(&self, yes: &str, no: &str) -> String {
        match self {
            Self::Run { name, programs, .. } => format!(
                "The {name} plugin wants to run {}. {yes} allows it, {no} does not.",
                list(programs, "and")
            ),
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
            Self::Run { name, programs, .. } => {
                format!("The {name} plugin does not run {}", list(programs, "or"))
            }
            Self::Install { name, .. } => {
                format!("The {name} plugin is not installed. install-plugin gets it later.")
            }
            Self::Update { name, old, .. } => format!("The {name} plugin stays at {old}"),
        }
    }
}

/// Some names as a part of a sentence, with a word before the last one.
fn list(names: &[String], word: &str) -> String {
    match names {
        [before @ .., last] if !before.is_empty() => {
            format!("{} {word} {last}", before.join(", "))
        }
        _ => names.concat(),
    }
}
