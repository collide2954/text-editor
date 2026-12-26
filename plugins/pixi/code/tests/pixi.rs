//! The crate with a real `pixi`, which downloads small packages:
//! `cargo test -p text-editor-pixi --test pixi -- --ignored`
#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod shared;

use std::fs;
use std::path::Path;

use shared::{Computer, now};
use text_editor_pixi::{
    Change, Environment, Group, Manifest, Plan, Project, Severity, Source, State, System, Task,
    install, update,
};

/// The platform of this computer and one of another system.
const PLATFORMS: (&str, &str) = if cfg!(windows) {
    ("win-64", "linux-64")
} else if cfg!(target_os = "macos") {
    ("osx-arm64", "win-64")
} else {
    ("linux-64", "win-64")
};

struct Folder {
    project: Project,
    computer: Computer,
    place: tempfile::TempDir,
}

impl Folder {
    /// A project with a manifest. `PLATFORM` in the text stands for the one of this computer.
    fn new(name: &str, text: &str) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let text = text.replace("PLATFORM", PLATFORMS.0).replace("OTHER", PLATFORMS.1);
        fs::write(folder.path().join(name), text).unwrap();
        let computer = Computer::new();
        let file = folder.path().join("src").join("a.rs");
        let project = now(Project::of(file.to_str().unwrap(), &computer)).unwrap();
        Self { project, computer, place: folder }
    }

    fn text(&self) -> String {
        fs::read_to_string(self.project.manifest()).unwrap()
    }

    fn environments(&self) -> Vec<Environment> {
        now(self.project.environments(&self.computer)).unwrap()
    }

    fn tasks(&self, current: &str) -> Vec<Task> {
        now(self.project.tasks(&self.environments(), current, &self.computer)).unwrap()
    }

    /// Returns the state of the environment `default`, and its direct packages with a version.
    fn state(&self) -> (State, Vec<String>) {
        let contents = now(self.project.contents(&self.environments()[0], &self.computer)).unwrap();
        let direct = contents.packages.into_iter().filter(|package| package.is_direct);
        (contents.state, direct.map(|package| package.name).collect())
    }

    /// Runs a command that must succeed, and returns its output.
    fn run(&self, words: &[String]) -> String {
        let output = self.computer.command(self.project.folder(), words);
        assert!(output.is_success, "{words:?}: {}", output.errors);
        output.output
    }

    /// Returns the severity of each finding with the text at its place.
    fn check(&self) -> Vec<(Severity, String, String)> {
        let text = self.text();
        let file = self.project.manifest();
        let findings = now(self.project.check(file, &text, &self.computer)).unwrap();
        let row = |found: text_editor_pixi::Finding| {
            (found.severity, text[found.range].to_owned(), found.message)
        };
        findings.into_iter().map(row).collect()
    }

    fn names(&self, folder: &str) -> Vec<String> {
        now(self.computer.names(self.place.path().join(folder).to_str().unwrap()))
    }
}

const TASKS: &str = r#"
[workspace]
name = "demo"
channels = ["conda-forge"]
platforms = ["PLATFORM", "OTHER"]

[tasks]
hello = "echo hello"
where = { cmd = "echo $PIXI_ENVIRONMENT_NAME", default-environment = "own" }
greet = { cmd = "echo {{ word }} {{ name }}", args = [{ arg = "word", choices = ["hi", "bye"] }, { arg = "name", default = "you" }], description = "Greet" }
all = [{ task = "hello" }, { task = "greet", args = ["hi"] }]
_hidden = "echo hidden"

[target.OTHER.tasks]
other = "echo other"

[feature.a.tasks]
hello = "echo a"
[feature.b.tasks]
hello = "echo b"
only-b = { cmd = ["echo", "only b"], default-environment = "own" }

[environments]
two = ["b", "a"]

[environments.own.tasks]
hello = "echo own"
"#;

#[test]
#[ignore = "it needs Pixi"]
fn the_tasks_of_all_environments_are_listed_and_run() {
    let folder = Folder::new("pixi.toml", TASKS);
    let tasks = folder.tasks("default");
    let rows: Vec<_> =
        tasks.iter().map(|task| (&task.name[..], &task.environment[..], task.detail())).collect();
    let row = |name, environment, detail: &str| (name, environment, detail.to_owned());
    assert_eq!(
        rows,
        [
            row("all", "default", "hello, greet"),
            row("greet", "default", "Greet"),
            row("hello", "default", "echo hello"),
            row("where", "own", "echo $PIXI_ENVIRONMENT_NAME"),
            row("hello", "two", "echo b"),
            row("hello", "own", "echo own"),
            row("only-b", "two", "echo only b"),
        ]
    );
    let run = |index: usize, values: &[&str]| {
        let values: Vec<String> = values.iter().map(|&value| value.into()).collect();
        folder.run(&tasks[index].command(&values).unwrap()).trim().replace('\r', "")
    };
    assert_eq!(run(0, &[]), "hello\nhi you");
    assert_eq!(run(1, &["bye", "all of you"]), "bye all of you");
    assert_eq!(run(2, &["again"]), "hello again");
    assert_eq!(run(3, &[]), "own");
    assert_eq!(run(4, &[]), "b");
    assert_eq!(run(5, &[]), "own");
    assert_eq!(folder.tasks("two")[2].command.as_deref(), Some("echo b"));
}

#[test]
#[ignore = "it needs Pixi"]
fn a_look_at_a_project_writes_no_file() {
    let text = format!("{TASKS}\n[dependencies]\njq = \"*\"\n");
    let folder = Folder::new("pixi.toml", &text);
    let environments = folder.environments();
    assert_eq!(folder.tasks("default").len(), 7);
    assert_eq!(folder.state().0, State::Missing);
    assert_eq!(folder.check(), []);
    let names: Vec<&str> = environments.iter().map(|environment| &environment.name[..]).collect();
    assert_eq!(names, ["default", "two", "own"]);
    assert_eq!(environments[1].features, ["b", "a", "default"]);
    assert_eq!(folder.names("."), ["pixi.toml"]);
}

#[test]
#[ignore = "it needs Pixi"]
fn an_environment_follows_the_lock_file_after_an_installation() {
    let folder = Folder::new(
        "pixi.toml",
        "[workspace]\nname = 'demo'\nchannels = ['conda-forge']\nplatforms = ['PLATFORM', 'OTHER']\n\
         [dependencies]\nripgrep = '*'\n[feature.o]\nplatforms = ['OTHER']\n[environments]\no = ['o']\n",
    );
    let project = &folder.project;
    let environments = folder.environments();
    assert_eq!([environments[0].is_supported, environments[1].is_supported], [true, false]);
    let plan = |state| project.after_opening(&environments[0], state, Some(true));
    assert_eq!(plan(folder.state().0), Plan::Run(install("default")));
    folder.run(&install("default"));
    assert_eq!(folder.state(), (State::Installed, vec!["ripgrep".into()]));
    assert_eq!(plan(folder.state().0), Plan::Nothing);

    let mut change = Change::new("bat", Source::Conda).add();
    change.insert(2, "--no-install".into());
    folder.run(&change);
    let (state, names) = folder.state();
    assert_eq!((state, names.len()), (State::Different, 2));
    folder.run(&install("default"));
    assert_eq!(folder.state().0, State::Installed);

    let mut change = Change::new("bat", Source::Conda).remove();
    change.insert(2, "--no-install".into());
    folder.run(&change);
    assert_eq!(folder.state(), (State::Different, vec!["ripgrep".into()]));
}

#[test]
#[ignore = "it needs Pixi"]
fn packages_are_added_removed_and_updated_in_each_table() {
    let folder = Folder::new(
        "pixi.toml",
        "[workspace]\nname = 'demo'\nchannels = ['conda-forge']\nplatforms = ['PLATFORM']\n\
         [feature.tools.tasks]\nx = 'x'\n[environments]\ntools = ['tools']\n",
    );
    let mut change = Change::new("ripgrep=14", Source::Conda);
    folder.run(&change.add());
    // In a project with several environments, this command only changes the lock file.
    assert_eq!(folder.state(), (State::Missing, vec!["ripgrep".into()]));
    folder.run(&install("default"));
    assert_eq!(folder.state(), (State::Installed, vec!["ripgrep".into()]));
    change.group = Group::Feature("tools".into());
    change.platform = Some(PLATFORMS.0.into());
    folder.run(&change.add());
    change.group = Group::Environment("own".into());
    change.platform = None;
    folder.run(&change.add());

    let text = folder.text();
    let dependencies = Manifest::read("pixi.toml", &text).dependencies();
    let mut groups: Vec<_> = dependencies.iter().map(|one| one.group.clone()).collect();
    groups.sort();
    let tools = Group::Feature("tools".into());
    assert_eq!(groups, [Group::Default, tools, Group::Environment("own".into())]);
    folder.run(&update(&["ripgrep".into()]));
    for dependency in dependencies {
        assert_eq!(dependency.name, "ripgrep");
        folder.run(&Change::from(dependency).remove());
    }
    assert_eq!(Manifest::read("pixi.toml", &folder.text()).dependencies(), []);
    folder.run(&install("default"));
    assert_eq!(folder.state(), (State::Installed, vec![]));
}

#[test]
#[ignore = "it needs Pixi"]
fn a_pyproject_has_packages_of_both_kinds() {
    let folder = Folder::new(
        "pyproject.toml",
        "[project]\nname = 'Py.Demo'\nversion = '0.1.0'\nrequires-python = '>=3.12'\n\
         dependencies = ['six']\n\
         [build-system]\nrequires = ['hatchling']\nbuild-backend = 'hatchling.build'\n\
         [tool.hatch.build.targets.wheel]\npackages = ['demo']\n\
         [tool.pixi.workspace]\nchannels = ['conda-forge']\nplatforms = ['PLATFORM']\n\
         [tool.pixi.dependencies]\npython = '3.13.*'\n\
         [tool.pixi.pypi-dependencies]\n\"Py.Demo\" = { path = '.', editable = true }\n",
    );
    fs::create_dir(folder.place.path().join("demo")).unwrap();
    fs::write(folder.place.path().join("demo/__init__.py"), "").unwrap();
    assert_eq!(folder.check(), []);
    folder.run(&install("default"));
    let (state, mut names) = folder.state();
    names.sort();
    assert_eq!(
        (state, names),
        (State::Installed, ["py_demo", "python", "six"].map(str::to_owned).into())
    );

    let mut change = Change::new("ruamel.yaml", Source::PyPi).add();
    change.insert(2, "--no-install".into());
    folder.run(&change);
    assert_eq!(folder.state().0, State::Different);
    folder.run(&install("default"));
    assert_eq!(folder.state().0, State::Installed);
    let text = folder.text();
    let manifest = Manifest::read("pyproject.toml", &text);
    let added = manifest.dependencies().into_iter().find(|one| one.name == "ruamel-yaml").unwrap();
    folder.run(&Change::from(added).remove());
    assert!(!folder.text().contains("ruamel"));
}

#[test]
#[ignore = "it needs Pixi"]
fn an_active_environment_has_the_variables_of_the_project() {
    let folder = Folder::new(
        "pixi.toml",
        "[workspace]\nname = 'demo'\nchannels = ['conda-forge']\nplatforms = ['PLATFORM']\n\
         [dependencies]\nripgrep = '*'\n[activation.env]\nOWN = 'value'\n",
    );
    let variables = || now(folder.project.variables("default", &folder.computer));
    assert_ne!(variables().unwrap_err(), "");
    folder.run(&install("default"));
    let variables = variables().unwrap();
    assert_eq!(variables["OWN"], "value");
    let prefix = Path::new(&variables["CONDA_PREFIX"]);
    assert!(variables["PATH"].starts_with(prefix.to_str().unwrap()));
}

#[test]
#[ignore = "it needs Pixi"]
fn a_search_finds_the_packages_of_the_channels() {
    let folder = Folder::new(
        "pixi.toml",
        "[workspace]\nname = 'demo'\nchannels = ['conda-forge']\nplatforms = ['PLATFORM']\n\
         [dependencies]\nrip\n",
    );
    let search = |typed: &str| now(folder.project.search(typed, &folder.computer)).unwrap();
    // Pixi takes the default channels for a manifest with an error.
    assert_ne!(search("ripgre"), []);
    fs::write(folder.project.manifest(), folder.text().replace("rip\n", "")).unwrap();
    let found = search("ripgre");
    assert!(found.iter().any(|one| one.name == "ripgrep" && one.version.starts_with('1')));
    assert!(found.iter().all(|one| one.name.starts_with("ripgre")), "{found:?}");
    assert!(search("numpy").len() > 5);
    assert_eq!(search("no-such-package-at-all"), []);

    let text = "[dependencies]\nripgre";
    let manifest = Manifest::read("pixi.toml", text);
    let found =
        now(folder.project.complete(&manifest, text.len(), &folder.computer)).unwrap().unwrap();
    assert!(found.items.iter().any(|item| item.text == "ripgrep"));
}

#[test]
#[ignore = "it needs Pixi"]
fn errors_and_warnings_are_at_their_places() {
    let start =
        "[workspace]\nname = \"demo\"\nchannels = [\"conda-forge\"]\nplatforms = [\"PLATFORM\"]\n";
    let check = |text: &str| Folder::new("pixi.toml", &format!("{start}{text}")).check();
    let places = |text: &str| -> Vec<(Severity, String)> {
        check(text).into_iter().map(|(severity, place, _)| (severity, place)).collect()
    };
    let error = |place: &str| vec![(Severity::Error, place.to_owned())];
    assert_eq!(places("[environments]\na = [\"nope\"]\n"), error("nope"));
    let wide = "\u{e9}\u{1f9ec}\u{65e5}";
    assert_eq!(places(&format!("[tasks]\n\ta = {{ cmd = \"{wide}\", bad = 1 }}\n")), error("bad"));
    assert_eq!(places("[tasks]\r\na = { cmd = \"x\", bad = 1 }\r\n"), error("bad"));
    assert_eq!(places("[tasks]\na = 1\n"), error("1"));

    let warnings = places(
        "[tasks]\na = { cmd = \"x\", depends_on = [\"b\"] }\nb = \"x\"\n\
         [feature.unused.dependencies]\njq = \"*\"\n[target.foo.tasks]\nc = \"x\"\n",
    );
    let mut names: Vec<&str> = warnings.iter().map(|(_, place)| &place[..]).collect();
    names.sort_unstable();
    assert_eq!(names, ["depends_on", "foo", "unused"]);
    assert!(warnings.iter().all(|(severity, _)| *severity == Severity::Warning));

    for (text, line) in [("[dependencies\njq = 1\n", 5), ("[dependencies]\njq = \"1\n", 6)] {
        let folder = Folder::new("pixi.toml", &format!("{start}{text}"));
        let (text, file) = (folder.text(), folder.project.manifest());
        let found = now(folder.project.check(file, &text, &folder.computer)).unwrap();
        assert_eq!(text[..found[0].range.start].lines().count(), line, "{found:?}");
    }
}

#[test]
#[ignore = "it needs Pixi"]
fn the_manifest_of_a_package_is_checked_from_its_folder() {
    let folder = Folder::new(
        "pixi.toml",
        "[workspace]\nchannels = ['conda-forge']\nplatforms = ['PLATFORM']\npreview = ['pixi-build']\n",
    );
    let package = folder.place.path().join("lib");
    fs::create_dir(&package).unwrap();
    let file = package.join("pixi.toml");
    let text = "[package]\nname = 'lib'\nversion = '0.1.0'\nbad = 1\n\
                [package.build]\nbackend = { name = 'pixi-build-cmake', version = '*' }\n";
    fs::write(&file, text).unwrap();
    let file = file.to_str().unwrap();
    assert_eq!(now(Project::of(file, &folder.computer)).unwrap(), folder.project);
    let found = now(folder.project.check(file, text, &folder.computer)).unwrap();
    assert_eq!((found.len(), &text[found[0].range.clone()]), (1, "bad"));
}
