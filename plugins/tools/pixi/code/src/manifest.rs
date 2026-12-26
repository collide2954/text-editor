use std::ops::Range;

use crate::outline::{Kind, Node, Outline, inside};

/// The channels in the manual of Pixi. Every other channel is offered once the manifest has it.
const CHANNELS: [&str; 5] = ["conda-forge", "bioconda", "robostack", "nvidia", "pytorch"];

/// The text of a `pixi.toml`, or of a `pyproject.toml` with a table for Pixi. The text can be
/// unfinished, and reading it runs nothing.
#[derive(Debug)]
pub struct Manifest<'a> {
    text: &'a str,
    outline: Outline,
    is_pyproject: bool,
}

/// The part of a manifest that contains a task or a dependency.
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Group {
    /// The tables at the top, which every environment gets by default.
    #[default]
    Default,
    Feature(String),
    /// The tables of one environment.
    Environment(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Conda,
    PyPi,
}

/// The table of a dependency, which `pixi add` and `pixi remove` select with an option.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Table {
    #[default]
    Run,
    Host,
    Build,
}

/// A dependency in the manifest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dependency {
    pub name: String,
    /// The version in the manifest, such as `>=1.8,<2`.
    pub requirement: Option<String>,
    pub source: Source,
    pub table: Table,
    pub group: Group,
    /// The platform, if the dependency is only for one.
    pub platform: Option<String>,
}

impl Source {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Conda => "Conda",
            Self::PyPi => "PyPI",
        }
    }
}

impl Dependency {
    /// Returns the place in the manifest in words, such as `feature lint, host`.
    pub fn place(&self) -> String {
        let group = match &self.group {
            Group::Default => "default".to_owned(),
            Group::Feature(name) => format!("feature {name}"),
            Group::Environment(name) => format!("environment {name}"),
        };
        let table = match self.table {
            Table::Run => None,
            Table::Host => Some("host"),
            Table::Build => Some("build"),
        };
        let source = (self.source == Source::PyPi).then_some(self.source.name());
        let platform = self.platform.as_deref();
        let words = [Some(&*group), table, platform, source].into_iter().flatten();
        words.collect::<Vec<_>>().join(", ")
    }
}

/// The candidates for a place in the manifest.
#[derive(Debug, PartialEq, Eq)]
pub struct Completion {
    /// The bytes that a candidate replaces.
    pub range: Range<usize>,
    pub items: Vec<Item>,
    /// Whether a longer name can have other candidates.
    pub is_partial: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub label: String,
    pub detail: String,
    /// The text for the manifest, with quotes where they are missing.
    pub text: String,
}

/// The candidates that the manifest itself has, or the start of a package name.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Candidates {
    Ready(Completion),
    Packages { range: Range<usize>, typed: String, is_quoted: bool },
}

/// The meaning of a name in a manifest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Role {
    Task,
    Feature,
    Environment,
    SolveGroup,
    Channel,
    Package,
}

/// The keys of an entry without those of its group and its platform.
struct Place<'a> {
    group: Group,
    platform: Option<&'a str>,
    keys: Vec<&'a str>,
}

impl<'a> Place<'a> {
    fn new(path: &'a [String]) -> Self {
        let mut keys: Vec<&str> = path.iter().map(String::as_str).collect();
        let group = match keys[..] {
            ["feature", name, _, ..] => Group::Feature(name.to_owned()),
            ["environments", name, _, ..] => Group::Environment(name.to_owned()),
            _ => Group::Default,
        };
        if group != Group::Default {
            keys.drain(..2);
        }
        let platform = match keys[..] {
            ["target", platform, _, ..] => {
                keys.drain(..2);
                Some(platform)
            }
            _ => None,
        };
        Self { group, platform, keys }
    }
}

impl<'a> Manifest<'a> {
    /// Reads a manifest. The name of its file decides where the tables of Pixi are.
    pub fn read(file: &str, text: &'a str) -> Self {
        let is_pyproject = file.ends_with("pyproject.toml");
        Self { text, outline: Outline::read(text), is_pyproject }
    }

    /// Whether the file belongs to Pixi. A `pyproject.toml` can be there for other programs only.
    pub fn is_for_pixi(&self) -> bool {
        !self.is_pyproject || self.outline.nodes.iter().any(|node| self.own(&node.path).is_some())
    }

    /// Whether the file has the workspace. The manifest of a package in a workspace does not, and
    /// Pixi then continues in the folders above.
    pub(crate) fn has_workspace(&self) -> bool {
        let has = |table: &str| {
            let keys = self.outline.nodes.iter().filter_map(|node| self.own(&node.path));
            keys.into_iter().any(|path| path.first().is_some_and(|first| first == table))
        };
        self.is_for_pixi() && (has("workspace") || has("project") || !has("package"))
    }

    /// Returns the place of the first syntax error.
    pub(crate) fn error(&self) -> Option<Range<usize>> {
        self.outline.error.clone()
    }

    /// Returns the path of an entry in the tables of Pixi, or `None` for an entry outside them.
    fn own<'p>(&self, path: &'p [String]) -> Option<&'p [String]> {
        if !self.is_pyproject {
            return Some(path);
        }
        match path {
            [tool, pixi, rest @ ..] if tool == "tool" && pixi == "pixi" && !rest.is_empty() => {
                Some(rest)
            }
            _ => None,
        }
    }

    /// Returns what a value refers to.
    fn role_of_value(&self, path: &[String]) -> Option<Role> {
        let path = self.own(path)?;
        let all: Vec<&str> = path.iter().map(String::as_str).collect();
        match all[..] {
            ["environments", _] | ["environments", _, "features"] => return Some(Role::Feature),
            ["environments", _, "solve-group"] => return Some(Role::SolveGroup),
            _ => {}
        }
        match Place::new(path).keys[..] {
            ["tasks", _, "depends-on" | "depends_on" | "task"]
            | ["tasks", _, "depends-on" | "depends_on", "task"] => Some(Role::Task),
            ["tasks", _, "environment" | "default-environment"]
            | ["tasks", _, "depends-on" | "depends_on", "environment"] => Some(Role::Environment),
            ["channels"]
            | ["channels", "channel"]
            | ["workspace" | "project", "channels"]
            | ["workspace" | "project", "channels", "channel"] => Some(Role::Channel),
            _ => None,
        }
    }

    /// Returns what the last key of a path is the name of.
    fn role_of_key(&self, path: &[String]) -> Option<Role> {
        let Some(path) = self.own(path) else {
            // Pixi makes a feature of each group in a `pyproject.toml`.
            let keys: Vec<&str> = path.iter().map(String::as_str).collect();
            let is_group = matches!(
                keys[..],
                ["dependency-groups", _] | ["project", "optional-dependencies", _]
            );
            return is_group.then_some(Role::Feature);
        };
        match path {
            [table, _] if table == "feature" => return Some(Role::Feature),
            [table, _] if table == "environments" => return Some(Role::Environment),
            [table, rest @ ..] if table == "package" || table == "workspace" => {
                return is_package(&Place::new(rest).keys).then_some(Role::Package);
            }
            _ => {}
        }
        let keys = Place::new(path).keys;
        match keys[..] {
            ["tasks", _] => Some(Role::Task),
            _ => is_package(&keys).then_some(Role::Package),
        }
    }

    /// Returns the candidates for a place in the text.
    pub(crate) fn candidates(&self, offset: usize) -> Option<Candidates> {
        let Some(node) = self.outline.at(offset) else {
            let array = self.outline.around(offset).filter(|node| node.kind == Kind::Array)?;
            let before = self.text[..offset].trim_end_matches([' ', '\t']);
            if !before.ends_with(['[', ',', '\n']) {
                return None;
            }
            let role = self.role_of_value(&array.path)?;
            return Some(self.ready(role, None, offset..offset, &array.path));
        };
        let range = inside(self.text, node.range.clone());
        if offset < range.start || range.end < offset {
            return None;
        }
        match &node.kind {
            Kind::Text(_) => {
                let role = self.role_of_value(&node.path)?;
                Some(self.ready(role, Some(node), range, &node.path))
            }
            Kind::Key => match self.role_of_key(&node.path)? {
                Role::Package => {
                    let typed = self.text[range.start..offset].to_owned();
                    let is_quoted = range != node.range;
                    Some(Candidates::Packages { range, typed, is_quoted })
                }
                Role::Feature => Some(self.ready(Role::Feature, Some(node), range, &node.path)),
                _ => None,
            },
            Kind::Other | Kind::Array | Kind::Table => None,
        }
    }

    /// Returns the names for a role. `node` is the one that a candidate replaces, and `path` its
    /// place.
    fn ready(
        &self,
        role: Role,
        node: Option<&Node>,
        range: Range<usize>,
        path: &[String],
    ) -> Candidates {
        let is_key = node.is_some_and(|node| node.kind == Kind::Key);
        let is_quoted = node.is_some_and(|node| node.range != range);
        // A task cannot run before itself.
        let user = self.own(path).and_then(|path| Place::new(path).keys.get(1).copied());
        let user = user.filter(|_| role == Role::Task);
        let mut names: Vec<(String, String)> = Vec::new();
        let others = self.outline.nodes.iter().filter(|other| Some(*other) != node);
        for other in others {
            let name = match &other.kind {
                Kind::Key if self.role_of_key(&other.path) == Some(role) => other.path.last(),
                Kind::Text(text) if self.role_of_value(&other.path) == Some(role) => {
                    // A reference can have a mistake. Only the names of solve groups and channels
                    // come from values, since the manifest does not define them anywhere else.
                    matches!(role, Role::SolveGroup | Role::Channel).then_some(text)
                }
                _ => None,
            };
            let is_usable = |name: &&String| is_simple(name) && Some(name.as_str()) != user;
            let Some(name) = name.filter(is_usable) else { continue };
            if names.iter().all(|(known, _)| known != name) {
                names.push((name.clone(), self.detail(role, other)));
            }
        }
        let known: &[&str] = match role {
            Role::Channel => &CHANNELS,
            Role::Environment => &["default"],
            _ => &[],
        };
        for name in known {
            if names.iter().all(|(other, _)| other != name) {
                names.push(((*name).to_owned(), String::new()));
            }
        }
        let items = names.into_iter().map(|(label, detail)| {
            let text = if is_quoted || (is_key && is_bare(&label)) {
                label.clone()
            } else {
                format!("\"{label}\"")
            };
            Item { label, detail, text }
        });
        Candidates::Ready(Completion { range, items: items.collect(), is_partial: false })
    }

    /// Returns the command of a task, and nothing for other names.
    fn detail(&self, role: Role, node: &Node) -> String {
        if role != Role::Task {
            return String::new();
        }
        self.value(&node.path, "cmd").unwrap_or_default()
    }

    /// Returns the text of an entry, which is either its value or that of one key in it.
    fn value(&self, path: &[String], key: &str) -> Option<String> {
        self.outline.nodes.iter().find_map(|node| {
            match (&node.kind, node.path.strip_prefix(path)) {
                (Kind::Text(text), Some([])) => Some(text.clone()),
                (Kind::Text(text), Some([own])) if own == key => Some(text.clone()),
                _ => None,
            }
        })
    }

    /// Returns the places that define the task, feature or environment at an offset. The one in the
    /// same table is first.
    pub fn definitions(&self, offset: usize) -> Vec<Range<usize>> {
        let Some(node) = self.outline.at(offset) else { return Vec::new() };
        let (role, name) = match &node.kind {
            Kind::Key => (self.role_of_key(&node.path), node.path.last()),
            Kind::Text(text) => (self.role_of_value(&node.path), Some(text)),
            _ => (None, None),
        };
        let (Some(role), Some(name)) = (role, name) else { return Vec::new() };
        if !matches!(role, Role::Task | Role::Feature | Role::Environment) {
            return Vec::new();
        }
        let mut found: Vec<&Node> = Vec::new();
        for other in &self.outline.nodes {
            let is_definition = other.kind == Kind::Key
                && other.path.last() == Some(name)
                && self.role_of_key(&other.path) == Some(role)
                && found.iter().all(|known| known.path != other.path);
            if is_definition {
                found.push(other);
            }
        }
        let shared = |other: &&Node| {
            let pairs = other.path.iter().zip(&node.path);
            std::cmp::Reverse(pairs.take_while(|(one, other)| one == other).count())
        };
        found.sort_by_key(shared);
        found.into_iter().map(|node| inside(self.text, node.range.clone())).collect()
    }

    /// Returns the dependencies that `pixi remove` can remove.
    pub fn dependencies(&self) -> Vec<Dependency> {
        let mut found: Vec<(&[String], Dependency)> = Vec::new();
        for node in &self.outline.nodes {
            let dependency = match &node.kind {
                Kind::Key if found.iter().any(|(path, _)| *path == node.path) => None,
                Kind::Key => self.dependency(node),
                Kind::Text(text) => self.python_dependency(&node.path, text),
                _ => None,
            };
            found.extend(dependency.map(|dependency| (&node.path[..], dependency)));
        }
        found.into_iter().map(|(_, dependency)| dependency).collect()
    }

    fn dependency(&self, node: &Node) -> Option<Dependency> {
        let place = Place::new(self.own(&node.path)?);
        let [table, name] = place.keys[..] else { return None };
        let (source, table) = match table {
            "dependencies" => (Source::Conda, Table::Run),
            "host-dependencies" => (Source::Conda, Table::Host),
            "build-dependencies" => (Source::Conda, Table::Build),
            "pypi-dependencies" => (Source::PyPi, Table::Run),
            _ => return None,
        };
        Some(Dependency {
            name: name.to_owned(),
            requirement: self.value(&node.path, "version"),
            source,
            table,
            group: place.group,
            platform: place.platform.map(str::to_owned),
        })
    }

    /// Reads an entry such as `requests>=2` in the tables of a `pyproject.toml` that belong to no
    /// single program.
    fn python_dependency(&self, path: &[String], text: &str) -> Option<Dependency> {
        if !self.is_pyproject {
            return None;
        }
        let keys: Vec<&str> = path.iter().map(String::as_str).collect();
        let group = match keys[..] {
            ["project", "dependencies"] => Group::Default,
            ["project", "optional-dependencies", name] | ["dependency-groups", name] => {
                Group::Feature(name.to_owned())
            }
            _ => return None,
        };
        let is_part = |letter: char| letter.is_ascii_alphanumeric() || "-_.".contains(letter);
        let name = text.split(|letter| !is_part(letter)).next().filter(|name| !name.is_empty())?;
        let requirement = Some(text[name.len()..].trim().to_owned());
        Some(Dependency {
            name: name.to_owned(),
            requirement: requirement.filter(|text| !text.is_empty()),
            source: Source::PyPi,
            table: Table::Run,
            group,
            platform: None,
        })
    }
}

/// Whether the keys are those of a Conda package in a table of dependencies or constraints.
fn is_package(keys: &[&str]) -> bool {
    let [table, _] = keys else { return false };
    let is_conda = !table.starts_with("pypi-") && *table != "extra-dependencies";
    is_conda && (table.ends_with("dependencies") || table.ends_with("constraints"))
}

/// Whether a name has the same form in every kind of quotes.
fn is_simple(name: &str) -> bool {
    let needs_escape = |letter: char| letter.is_control() || "\"'\\".contains(letter);
    !name.is_empty() && !name.contains(needs_escape)
}

/// Whether a key can be written without quotes.
fn is_bare(name: &str) -> bool {
    name.chars().all(|letter| letter.is_ascii_alphanumeric() || "-_".contains(letter))
}

/// Returns a package name as a key.
pub(crate) fn key(name: &str, is_quoted: bool) -> String {
    if is_quoted || is_bare(name) { name.to_owned() } else { format!("\"{name}\"") }
}
