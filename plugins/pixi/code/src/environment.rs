use std::collections::BTreeSet;

use serde::Deserialize;
use text_editor_interface::path;

use crate::{Dependency, Group, Project, Source, System};

/// An environment that the manifest defines. It can be missing on the disk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Environment {
    pub name: String,
    /// The features in their order of precedence.
    pub features: Vec<String>,
    /// The folder of the environment. The settings of Pixi can place it outside the project.
    pub folder: String,
    /// Whether the environment is for this computer.
    pub is_supported: bool,
}

/// The packages of an environment according to the lock file, compared with its folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Contents {
    pub packages: Vec<Package>,
    pub state: State,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Installed,
    /// The folder does not exist.
    Missing,
    /// The folder has other packages than the lock file, for example after `git pull` or after
    /// `pixi add` in a project with several environments.
    Different,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Package {
    pub name: String,
    /// The version, or `None` for a package from a local folder.
    pub version: Option<String>,
    pub source: Source,
    /// Whether the manifest names the package, and not only another package.
    pub is_direct: bool,
    /// Whether the folder has this version.
    pub is_installed: bool,
}

impl Environment {
    /// Whether the environment has the packages of a group.
    pub fn has(&self, group: &Group) -> bool {
        match group {
            Group::Default => self.features.iter().any(|name| name == "default"),
            Group::Feature(name) => self.features.contains(name),
            Group::Environment(name) => self.name == *name,
        }
    }
}

impl Package {
    /// Whether a line of the manifest is for this package.
    pub fn is_from(&self, dependency: &Dependency) -> bool {
        let is_same = match self.source {
            Source::Conda => self.name.eq_ignore_ascii_case(&dependency.name),
            Source::PyPi => normal(&self.name, '_') == normal(&dependency.name, '_'),
        };
        is_same && self.source == dependency.source
    }
}

/// The output of `pixi info --json`.
#[derive(Deserialize)]
struct Info {
    environments_info: Vec<Described>,
}

#[derive(Deserialize)]
struct Described {
    name: String,
    features: Vec<String>,
    prefix: String,
    /// The platform that Pixi selects for this computer.
    #[serde(default)]
    selected_platform: Option<serde_json::Value>,
}

/// A package in the output of `pixi list --json`.
#[derive(Deserialize)]
struct Listed {
    name: String,
    version: Option<String>,
    build: Option<String>,
    kind: String,
    is_explicit: bool,
}

/// The names of the packages in the folder of an environment.
struct Folder {
    /// The files in `conda-meta` without their extension, such as `jq-1.8.2-h280c20c_1`.
    conda: BTreeSet<String>,
    /// The names and versions of the Python packages in their normal form.
    python: BTreeSet<(String, String)>,
}

impl Project {
    /// Returns the environments of the project, with `default` first.
    pub async fn environments(&self, system: &impl System) -> Result<Vec<Environment>, String> {
        let info: Info = self.json(&["info", "--json"], system).await?;
        let environments = info.environments_info.into_iter().map(|described| Environment {
            name: described.name,
            features: described.features,
            folder: described.prefix,
            is_supported: described.selected_platform.is_some(),
        });
        Ok(environments.collect())
    }

    /// Returns the packages of an environment and whether they are installed.
    pub async fn contents(
        &self,
        environment: &Environment,
        system: &impl System,
    ) -> Result<Contents, String> {
        let options = ["list", "--json", "--frozen", "--no-install", "--environment"];
        let arguments = [&options[..], &[&environment.name]].concat();
        let listed: Vec<Listed> = match self.json(&arguments, system).await {
            // The environment is new, or the lock file does not exist yet.
            Err(message) if message.contains("no entry for platform") => Vec::new(),
            listed => listed?,
        };
        Ok(contents(listed, Folder::read(&environment.folder, system).await))
    }
}

fn contents(listed: Vec<Listed>, folder: Option<Folder>) -> Contents {
    let exists = folder.is_some();
    let mut folder = folder.unwrap_or(Folder { conda: BTreeSet::new(), python: BTreeSet::new() });
    let packages: Vec<Package> = listed
        .into_iter()
        .map(|package| {
            let source = if package.kind == "pypi" { Source::PyPi } else { Source::Conda };
            let is_installed = match source {
                Source::Conda => folder.take_conda(&package),
                Source::PyPi => folder.has_python(&package),
            };
            let Listed { name, version, is_explicit: is_direct, .. } = package;
            Package { name, version, source, is_direct, is_installed }
        })
        .collect();
    // Conda packages with Python code are among those of Python, so only `conda-meta` shows a
    // package that the lock file does not have.
    let is_same = folder.conda.is_empty() && packages.iter().all(|package| package.is_installed);
    let state = match (exists, is_same) {
        (false, _) => State::Missing,
        (true, true) => State::Installed,
        (true, false) => State::Different,
    };
    Contents { packages, state }
}

impl Folder {
    async fn read(folder: &str, system: &impl System) -> Option<Self> {
        let names = system.names(&path::join(folder, "conda-meta")).await;
        // Pixi writes this file at the end of an installation.
        if !names.iter().any(|name| name == "pixi") {
            return None;
        }
        let names = names.iter().filter_map(|name| name.strip_suffix(".json"));
        // Files of Pixi itself have a point at the start.
        let conda = names.filter(|name| !name.starts_with('.')).map(str::to_owned).collect();
        let library = path::join(folder, "lib");
        let versions = system.names(&library).await;
        let versions = versions.iter().filter(|name| name.starts_with("python"));
        let unix = versions.map(|version| path::join(&library, version));
        let mut python = BTreeSet::new();
        for library in unix.chain([path::join(folder, "Lib")]) {
            let names = system.names(&path::join(&library, "site-packages")).await;
            python.extend(names.iter().filter_map(|name| {
                let (name, version) = name.strip_suffix(".dist-info")?.rsplit_once('-')?;
                Some((normal(name, '_'), normal(version, '.')))
            }));
        }
        Some(Self { conda, python })
    }

    /// Whether the folder has a Conda package. The names that remain at the end are not in the lock file.
    fn take_conda(&mut self, package: &Listed) -> bool {
        let Listed { name, version, build, .. } = package;
        if let (Some(version), Some(build)) = (version, build) {
            return self.conda.remove(&format!("{name}-{version}-{build}"));
        }
        // The version of a package from a local folder is known only after its build. The last two
        // parts of a file name are the version and the build.
        let is_own = |file: &&String| file.rsplitn(3, '-').nth(2) == Some(name);
        let found = self.conda.iter().find(is_own).cloned();
        found.is_some_and(|file| self.conda.remove(&file))
    }

    fn has_python(&self, package: &Listed) -> bool {
        let name = normal(&package.name, '_');
        let version = package.version.as_ref().map(|version| normal(version, '.'));
        self.python.iter().any(|(own_name, own_version)| {
            *own_name == name && version.as_ref().is_none_or(|version| version == own_version)
        })
    }
}

/// Returns a name or version in lowercase with one kind of separator, since `ruamel.yaml`,
/// `ruamel-yaml` and `ruamel_yaml` are the same package.
fn normal(text: &str, separator: char) -> String {
    let mut normal = String::new();
    for letter in text.chars() {
        if letter.is_alphanumeric() {
            normal.extend(letter.to_lowercase());
        } else if !normal.ends_with(separator) {
            normal.push(separator);
        }
    }
    normal
}
