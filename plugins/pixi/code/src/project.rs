use std::collections::BTreeMap;
use std::ops::Range;

use serde::Deserialize;
use serde::de::DeserializeOwned;
use text_editor_interface::path;

use crate::manifest::{Candidates, key};
use crate::{Call, Completion, Item, Manifest, Output, System, check};

/// The names of a manifest in the order in which Pixi looks for them.
const MANIFESTS: [&str; 2] = ["pixi.toml", "pyproject.toml"];

/// A folder with a manifest of Pixi.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Project {
    folder: String,
    manifest: String,
}

/// The output of `pixi shell-hook --json`.
#[derive(Deserialize)]
struct Hook {
    environment_variables: BTreeMap<String, String>,
}

impl Project {
    /// Returns the project of a file or folder. A manifest belongs to its own project. This only reads
    /// the manifests in the folder and in those above it.
    pub async fn of(path: &str, system: &impl System) -> Option<Self> {
        let mut folder = Some(path);
        while let Some(current) = folder {
            for name in MANIFESTS {
                let manifest = path::join(current, name);
                let text = system.read(&manifest).await;
                if text.is_some_and(|text| Manifest::read(name, &text).has_workspace()) {
                    return Some(Self { folder: current.to_owned(), manifest });
                }
            }
            folder = path::parent(current);
        }
        None
    }

    pub fn folder(&self) -> &str {
        &self.folder
    }

    /// Returns the path of the manifest.
    pub fn manifest(&self) -> &str {
        &self.manifest
    }

    /// Returns the name of the folder.
    pub fn name(&self) -> &str {
        path::name(&self.folder)
    }

    /// Returns the variables of an active environment, among them its `PATH`. The environment must
    /// be installed. This runs the activation scripts of the project and its packages.
    pub async fn variables(
        &self,
        environment: &str,
        system: &impl System,
    ) -> Result<BTreeMap<String, String>, String> {
        let options = ["shell-hook", "--json", "--frozen", "--no-install", "--environment"];
        let hook: Hook = self.json(&[&options[..], &[environment]].concat(), system).await?;
        Ok(hook.environment_variables)
    }

    /// Returns the candidates for a place in a manifest of the project. A package name starts a
    /// search in the channels.
    pub async fn complete(
        &self,
        manifest: &Manifest<'_>,
        offset: usize,
        system: &impl System,
    ) -> Result<Option<Completion>, String> {
        let (range, typed, is_quoted): (Range<usize>, _, _) = match manifest.candidates(offset) {
            None => return Ok(None),
            Some(Candidates::Ready(completion)) => return Ok(Some(completion)),
            Some(Candidates::Packages { range, typed, is_quoted }) => (range, typed, is_quoted),
        };
        let items = self.search(&typed, system).await?.into_iter().map(|found| Item {
            text: key(&found.name, is_quoted),
            label: found.name,
            detail: found.version,
        });
        Ok(Some(Completion { range, items: items.collect(), is_partial: true }))
    }

    /// Runs `pixi` in the project and returns its output, or the message of an error.
    pub(crate) async fn output(
        &self,
        arguments: &[&str],
        system: &impl System,
    ) -> Result<String, String> {
        let output = system.run(&call(&self.folder, arguments)).await?;
        if output.is_success { Ok(output.output) } else { Err(failure(&output)) }
    }

    pub(crate) async fn json<T: DeserializeOwned>(
        &self,
        arguments: &[&str],
        system: &impl System,
    ) -> Result<T, String> {
        let output = self.output(arguments, system).await?;
        serde_json::from_str(&output)
            .map_err(|error| format!("the output of pixi {} is unknown: {error}", arguments[0]))
    }
}

/// Returns a call with an output that programs can read.
pub(crate) fn call(folder: &str, arguments: &[&str]) -> Call {
    let options = ["--color", "never", "--no-progress"];
    Call {
        arguments: arguments.iter().chain(&options).map(|&word| word.to_owned()).collect(),
        folder: folder.to_owned(),
        // The errors then have the form for screen readers, which names lines and columns.
        variables: vec![("NO_GRAPHICS".to_owned(), "1".to_owned())],
    }
}

/// Returns the message of a run that failed.
pub(crate) fn failure(output: &Output) -> String {
    let finding = check::read(&output.errors, "", "").into_iter().next();
    let last = output.errors.lines().rfind(|line| !line.trim().is_empty());
    match (finding, last) {
        (Some(finding), _) => finding.message,
        (None, Some(last)) => last.trim().to_owned(),
        (None, None) => "pixi failed without a message".to_owned(),
    }
}
