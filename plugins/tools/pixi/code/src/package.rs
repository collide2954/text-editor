use crate::{Dependency, Group, Source, Table};

/// The packages and the place in the manifest for `pixi add` and `pixi remove`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    /// The names, for an addition also with versions, such as `jq>=1.8`.
    pub packages: Vec<String>,
    pub source: Source,
    pub table: Table,
    pub group: Group,
    /// The platform, if the change is only for one.
    pub platform: Option<String>,
}

impl Change {
    /// Returns the change for one package in the tables that every environment gets.
    pub fn new(package: &str, source: Source) -> Self {
        Self {
            packages: vec![package.to_owned()],
            source,
            table: Table::default(),
            group: Group::default(),
            platform: None,
        }
    }

    /// Returns the command that adds the packages to the manifest, the lock file and the
    /// environment.
    pub fn add(&self) -> Vec<String> {
        self.command("add")
    }

    /// Returns the command that removes the packages from the manifest, the lock file and the
    /// environment.
    pub fn remove(&self) -> Vec<String> {
        self.command("remove")
    }

    fn command(&self, name: &str) -> Vec<String> {
        let mut words = vec!["pixi", name];
        words.extend((self.source == Source::PyPi).then_some("--pypi"));
        match self.table {
            Table::Run => {}
            Table::Host => words.push("--host"),
            Table::Build => words.push("--build"),
        }
        match &self.group {
            Group::Default => {}
            Group::Feature(name) => words.extend(["--feature", name]),
            Group::Environment(name) => words.extend(["--environment", name]),
        }
        if let Some(platform) = &self.platform {
            words.extend(["--platform", platform]);
        }
        // Without this, a name with a hyphen at the start would be an option.
        words.push("--");
        words.extend(self.packages.iter().map(String::as_str));
        words.into_iter().map(str::to_owned).collect()
    }
}

impl From<Dependency> for Change {
    fn from(dependency: Dependency) -> Self {
        let Dependency { name, source, table, group, platform, .. } = dependency;
        Self { packages: vec![name], source, table, group, platform }
    }
}

/// Returns the command that updates packages to the newest versions that the manifest allows. No
/// packages stand for all.
pub fn update(packages: &[String]) -> Vec<String> {
    let mut words = vec!["pixi".to_owned(), "update".to_owned(), "--".to_owned()];
    words.extend(packages.iter().cloned());
    words
}
