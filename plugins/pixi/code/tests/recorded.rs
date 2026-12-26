//! The reading of outputs that Pixi 0.87.0 wrote.
#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod shared;

use shared::{Recorded, now};
use wasm_plugin_pixi::{
    Argument, Change, Environment, Finding, Found, Group, Package, Plan, Project, Severity, Source,
    State, Table, Task, install, update,
};

const FILE: &str = "/p/pixi.toml";

fn project() -> Project {
    now(Project::of(FILE, &Recorded::with(FILE, "[workspace]"))).unwrap()
}

fn environment(name: &str, features: &[&str]) -> Environment {
    Environment {
        name: name.into(),
        features: features.iter().map(|&feature| feature.into()).collect(),
        folder: format!("/p/.pixi/envs/{name}"),
        is_supported: true,
    }
}

fn words(words: &[String]) -> String {
    words.join(" ")
}

#[test]
fn a_project_is_the_nearest_folder_with_a_workspace() {
    let mut system = Recorded::with("/a/pixi.toml", "[workspace]");
    system.files.insert("/a/b/pyproject.toml".into(), "[project]\n[tool.ruff]".into());
    system.files.insert("/a/b/c/pixi.toml".into(), "[package]\nname = 'c'".into());
    system.files.insert("/a/d/pyproject.toml".into(), "[tool.pixi.project]".into());
    let manifest =
        |file| now(Project::of(file, &system)).map(|project| project.manifest().to_owned());
    assert_eq!(manifest("/a/x.rs").unwrap(), "/a/pixi.toml");
    assert_eq!(manifest("/a/b/c/x.rs").unwrap(), "/a/pixi.toml");
    assert_eq!(manifest("/a/d/x.py").unwrap(), "/a/d/pyproject.toml");
    assert_eq!(manifest("/x.rs"), None);
    let project = now(Project::of("/a/b/c/x.rs", &system)).unwrap();
    assert_eq!((project.folder(), project.name()), ("/a", "a"));
}

#[test]
fn pixi_toml_takes_precedence_in_a_folder() {
    let mut system = Recorded::with("/a/pyproject.toml", "[tool.pixi.workspace]");
    system.files.insert("/a/pixi.toml".into(), "[workspace".into());
    assert_eq!(now(Project::of("/a/b", &system)).unwrap().manifest(), "/a/pixi.toml");
}

#[test]
fn a_project_on_windows_has_its_separators() {
    let system = Recorded::with(r"C:\a\pixi.toml", "[workspace]");
    let project = now(Project::of(r"C:\a\src\x.rs", &system)).unwrap();
    assert_eq!((project.folder(), project.name()), (r"C:\a", "a"));
}

const TASKS: &str = r#"[
  {"environment": "default", "tasks": [], "features": [{"name": "default", "tasks": [
    {"name": "test", "cmd": "pytest", "description": null, "depends_on": [], "args": null},
    {"name": "_hidden", "cmd": "x", "description": null, "depends_on": [], "args": null},
    {"name": "build", "cmd": "make", "description": "Build it", "depends_on": [], "args": null},
    {"name": "all", "cmd": null, "description": null, "args": null, "depends_on": [
      {"task_name": "test", "args": null, "environment": null},
      {"task_name": "build", "args": null, "environment": null}]}
  ]}]},
  {"environment": "lint", "tasks": [
    {"name": "own", "cmd": "o", "description": null, "depends_on": [], "args": null}
  ], "features": [
    {"name": "a", "tasks": [
      {"name": "test", "cmd": "a", "description": null, "depends_on": [], "args": null},
      {"name": "own", "cmd": "a", "description": null, "depends_on": [], "args": null}]},
    {"name": "b", "tasks": [
      {"name": "test", "cmd": "b", "description": null, "depends_on": [], "args": [
        {"name": "part", "default": null, "choices": ["x", "y"]},
        {"name": "count", "default": "1", "choices": null}]}]},
    {"name": "default", "tasks": [
      {"name": "build", "cmd": "make", "description": "Build it", "depends_on": [], "args": null}]}
  ]}
]"#;

fn tasks(current: &str) -> Vec<Task> {
    let environments =
        [environment("default", &["default"]), environment("lint", &["b", "a", "default"])];
    let system = Recorded::default().output("task list --json", TASKS);
    now(project().tasks(&environments, current, &system)).unwrap()
}

fn rows(tasks: &[Task]) -> Vec<(&str, &str, String)> {
    tasks.iter().map(|task| (&task.name[..], &task.environment[..], task.detail())).collect()
}

#[test]
fn the_tasks_of_the_environment_in_use_are_first() {
    let row = |name, environment, detail: &str| (name, environment, detail.to_owned());
    assert_eq!(
        rows(&tasks("default")),
        [
            row("all", "default", "test, build"),
            row("build", "default", "Build it"),
            row("test", "default", "pytest"),
            row("own", "lint", "o"),
            row("test", "lint", "b"),
        ]
    );
    assert_eq!(
        rows(&tasks("lint")),
        [
            row("build", "lint", "Build it"),
            row("own", "lint", "o"),
            row("test", "lint", "b"),
            row("all", "default", "test, build"),
            row("test", "default", "pytest"),
        ]
    );
}

#[test]
fn a_task_checks_the_values_of_its_arguments() {
    let tasks = tasks("lint");
    let command = |values: &[&str]| {
        let values: Vec<String> = values.iter().map(|&value| value.into()).collect();
        tasks[2].command(&values).map(|command| words(&command))
    };
    assert_eq!(command(&["x"]).unwrap(), "pixi run --environment lint test x");
    assert_eq!(command(&["y", "2"]).unwrap(), "pixi run --environment lint test y 2");
    assert_eq!(command(&[]).unwrap_err(), "the task test needs a value for part");
    assert_eq!(command(&["z"]).unwrap_err(), "part can be x, y");
    assert_eq!(command(&["x", "1", "2"]).unwrap_err(), "the task test has only 2 arguments");
}

#[test]
fn an_argument_has_its_default_value_and_choices() {
    let choices = Some(vec!["x".into(), "y".into()]);
    let part = Argument { name: "part".into(), default: None, choices };
    let count = Argument { name: "count".into(), default: Some("1".into()), choices: None };
    assert_eq!(tasks("lint")[2].arguments, [part, count]);
}

#[test]
fn a_task_without_named_arguments_takes_each_value() {
    let task = &tasks("default")[2];
    assert_eq!(task.arguments.len(), 0);
    let command = task.command(&["-k".into(), "a b".into()]).unwrap();
    assert_eq!(command, ["pixi", "run", "--environment", "default", "test", "-k", "a b"]);
}

const INFO: &str = r#"{"platform": "linux-64", "environments_info": [
  {"name": "default", "features": ["default"], "prefix": "/p/.pixi/envs/default",
   "selected_platform": {"name": "linux-64", "subdir": "linux-64", "virtual_packages": []}},
  {"name": "win", "features": ["win", "default"], "prefix": "/e/win", "selected_platform": null}
]}"#;

#[test]
fn an_environment_for_another_computer_is_not_supported() {
    let system = Recorded::default().output("info --json", INFO);
    let environments = now(project().environments(&system)).unwrap();
    let mut other = environment("win", &["win", "default"]);
    (other.folder, other.is_supported) = ("/e/win".into(), false);
    assert_eq!(environments, [environment("default", &["default"]), other]);
}

const LIST: &str = r#"[
  {"name": "jq", "version": "1.8.2", "build": "h2_1", "kind": "conda", "is_explicit": true},
  {"name": "my-lib", "version": null, "build": null, "kind": "conda", "is_explicit": true},
  {"name": "Ruamel.Yaml", "version": "0.18.5", "build": null, "kind": "pypi", "is_explicit": false},
  {"name": "demo", "version": null, "build": null, "kind": "pypi", "is_explicit": true}
]"#;

const META: [&str; 6] = [
    "history",
    "pixi",
    "pixi_env_prefix",
    ".pixi-environment-fingerprint",
    "jq-1.8.2-h2_1.json",
    "my-lib-0.1.0-h0_0.json",
];

fn installed(meta: &[&str], python: &[&str]) -> Recorded {
    Recorded::default()
        .output("list --json --frozen --no-install --environment default", LIST)
        .folder("/p/.pixi/envs/default/conda-meta", meta)
        .folder("/p/.pixi/envs/default/lib", &["libz.so", "python3.13t"])
        .folder("/p/.pixi/envs/default/lib/python3.13t/site-packages", python)
}

/// Returns the state and the names of the packages that are not installed.
fn missing(system: &Recorded) -> (State, Vec<String>) {
    let contents = now(project().contents(&environment("default", &[]), system)).unwrap();
    let missing = contents.packages.into_iter().filter(|package| !package.is_installed);
    (contents.state, missing.map(|package| package.name).collect())
}

#[test]
fn an_environment_with_the_packages_of_the_lock_file_is_installed() {
    let python = ["ruamel_yaml-0.18.5.dist-info", "demo-0.1.0.dist-info", "ruamel"];
    let system = installed(&META, &python);
    assert_eq!(missing(&system), (State::Installed, vec![]));
    let contents = now(project().contents(&environment("default", &[]), &system)).unwrap();
    let expected = Package {
        name: "jq".into(),
        version: Some("1.8.2".into()),
        source: Source::Conda,
        is_direct: true,
        is_installed: true,
    };
    assert_eq!(contents.packages[0], expected);
}

#[test]
fn an_environment_with_other_packages_is_different() {
    let python = ["ruamel.yaml-0.18.5.dist-info", "demo-0.1.0.dist-info"];
    let different = |names: &[&str]| {
        (State::Different, names.iter().map(|&name| name.to_owned()).collect::<Vec<_>>())
    };
    let mut meta = META;
    meta[4] = "jq-1.8.1-h2_1.json";
    assert_eq!(missing(&installed(&meta, &python)), different(&["jq"]));
    assert_eq!(missing(&installed(&META, &python[..1])), different(&["demo"]));
    let old = ["ruamel.yaml-0.18.4.dist-info", python[1]];
    assert_eq!(missing(&installed(&META, &old)), different(&["Ruamel.Yaml"]));
    let more = [&META[..], &["bat-1-h_0.json"]].concat();
    assert_eq!(missing(&installed(&more, &python)), different(&[]));
}

#[test]
fn an_environment_without_the_file_of_pixi_is_missing() {
    let all = ["jq", "my-lib", "Ruamel.Yaml", "demo"].map(str::to_owned).to_vec();
    assert_eq!(missing(&installed(&[], &[])), (State::Missing, all.clone()));
    assert_eq!(missing(&installed(&META[4..], &[])), (State::Missing, all));
}

#[test]
fn an_environment_without_an_entry_in_the_lock_file_has_no_packages() {
    let message = "Error: the lock file has no entry for platform 'linux-64' in environment \
                   'default'\n    Diagnostic severity: error\n\n";
    let system = Recorded::default().error("list", message);
    assert_eq!(missing(&system), (State::Missing, vec![]));
    let system = system.folder("/p/.pixi/envs/default/conda-meta", &META);
    assert_eq!(missing(&system), (State::Different, vec![]));
    let system =
        Recorded::default().error("list", "Error: other\n    Diagnostic severity: error\n");
    assert!(now(project().contents(&environment("default", &[]), &system)).is_err());
}

#[test]
fn a_question_comes_once_before_an_installation() {
    let (project, own) = (project(), environment("default", &[]));
    let question = Plan::Ask("Let Pixi install and update the environments of p?".into());
    let run = Plan::Run(install("default"));
    for state in [State::Missing, State::Different] {
        assert_eq!(project.after_opening(&own, state, None), question);
        assert_eq!(project.after_opening(&own, state, Some(true)), run);
        assert_eq!(project.after_opening(&own, state, Some(false)), Plan::Nothing);
    }
    assert_eq!(project.after_opening(&own, State::Installed, None), Plan::Nothing);
    let mut other = own;
    other.is_supported = false;
    assert_eq!(project.after_opening(&other, State::Missing, None), Plan::Nothing);
}

#[test]
fn a_command_of_the_user_asks_again_after_a_no() {
    let project = project();
    let task = || vec!["pixi".to_owned(), "run".to_owned()];
    let before = |state, answer| project.before(task(), state, answer);
    assert_eq!(before(State::Installed, None), Plan::Run(task()));
    assert_eq!(before(State::Missing, Some(true)), Plan::Run(task()));
    assert!(matches!(before(State::Missing, None), Plan::Ask(_)));
    assert!(matches!(before(State::Different, Some(false)), Plan::Ask(_)));
}

#[test]
fn a_change_of_packages_names_its_table() {
    let mut change = Change::new("jq>=1.8", Source::Conda);
    assert_eq!(words(&change.add()), "pixi add -- jq>=1.8");
    assert_eq!(words(&change.remove()), "pixi remove -- jq>=1.8");
    change.group = Group::Feature("lint".into());
    change.table = Table::Host;
    change.platform = Some("linux-64".into());
    assert_eq!(
        words(&change.add()),
        "pixi add --host --feature lint --platform linux-64 -- jq>=1.8"
    );
    change.table = Table::Build;
    change.platform = None;
    change.group = Group::Environment("ci".into());
    assert_eq!(words(&change.add()), "pixi add --build --environment ci -- jq>=1.8");
    assert_eq!(words(&Change::new("six", Source::PyPi).add()), "pixi add --pypi -- six");
    assert_eq!(words(&update(&["jq".into()])), "pixi update -- jq");
}

#[test]
fn a_search_reads_both_forms_of_its_output() {
    let single = "jql-9.0.6-hf19af3b_0\n--------------------\n\nName                jql\n\
                  Version             9.0.6\nBuild               hf19af3b_0\n\nDependencies:\n \
                  - libgcc >=15\n\nRun exports:\n\nOther Versions (22):\nVersion  Build\n\
                  9.0.5    hf19af3b_0\n... and 19 more\n";
    let found = |system: &Recorded| now(project().search("jq", system));
    let expected = Found { name: "jql".into(), version: "9.0.6".into() };
    assert_eq!(found(&Recorded::default().output("search jq*", single)), Ok(vec![expected]));
    let none = "Error: no packages found matching 'jq*'\n    Diagnostic severity: error\n\
                diagnostic help: Try glob patterns like 'python*' or '*numpy*'\n\n";
    assert_eq!(found(&Recorded::default().error("search", none)), Ok(vec![]));
    let offline = "Error: failed to fetch repodata\n    Diagnostic severity: error\n    \
                   Caused by: error sending request\n\n";
    let message = "failed to fetch repodata: error sending request";
    assert_eq!(found(&Recorded::default().error("search", offline)), Err(message.into()));
    assert_eq!(
        found(&Recorded::default()).unwrap_err().split(':').next(),
        Some("no pixi for search jq* --limit-packages 50 --limit 1 --color never --no-progress")
    );
}

/// Returns the findings of a check, each with the text at its place.
fn check(text: &str, errors: &str) -> Vec<(String, Finding)> {
    let system = if errors.starts_with("Error") {
        Recorded::default().error("task list", errors)
    } else {
        Recorded::default().output("task list", "[]")
    };
    let mut system = system;
    system.outputs[0].1.errors = errors.into();
    let findings = now(project().check(FILE, text, &system)).unwrap();
    findings.into_iter().map(|finding| (text[finding.range.clone()].to_owned(), finding)).collect()
}

#[test]
fn an_error_is_at_its_label() {
    let text = "[workspace]\n[tasks]\r\n\ta = { cmdd = \"\u{65e5}\u{65e5}\u{e9}\", b = 1 }\n";
    let errors = "Error: Unexpected keys, expected only 'cmd', 'args'\n    Diagnostic severity: error\n\
                  Begin snippet for /p/pixi.toml starting at line 2, column 1\n\n\
                  snippet line 2: [tasks]\n\
                  snippet line 3: \ta = { cmdd = \"\u{65e5}\u{65e5}\u{e9}\", b = 1 }\n    \
                  label at line 3, columns 8 to 11: 'cmdd' was not expected here\n    \
                  label at line 3, column 24: 'b' was not expected here\n\
                  diagnostic help: Did you mean 'cmd'?\n\n";
    let found = check(text, errors);
    let places: Vec<_> =
        found.iter().map(|(place, finding)| (&place[..], &finding.message[..])).collect();
    let message = "Unexpected keys, expected only 'cmd', 'args'";
    assert_eq!(
        places,
        [
            ("cmdd", &format!("{message}: 'cmdd' was not expected here")[..]),
            ("b", &format!("{message}: 'b' was not expected here")),
        ]
    );
    assert_eq!(found[0].1.severity, Severity::Error);
    assert_eq!(found[0].1.help.as_deref(), Some("Did you mean 'cmd'?"));
}

const WARNINGS: &str = "\
 WARN Encountered ambiguous version specifier `1`, could be `1.*` but assuming you meant `==1`.
 WARN Encountered 2 warnings while parsing the manifest:
The `project` field is deprecated. Use `workspace` instead.
    Diagnostic severity: warning
Begin snippet for /p/pixi.toml starting at line 1, column 1

snippet line 1: [project]
    label starting at line 1, column 1: replace this with 'workspace'
snippet line 2: platforms = [\"linux-64\"]
    label ending at line 2, column 24: replace this with 'workspace'
snippet line 3: [tasks]

The target selector 'foo' does not match any of the platforms supported by the workspace
    Diagnostic severity: warning
Begin snippet for /p/pixi.toml starting at line 1, column 1

snippet line 1: [project]
snippet line 2: platforms = [\"linux-64\"]
    label at line 2, columns 13 to 24: the platforms supported by the workspace are defined here
snippet line 3: [tasks]
    label at line 5, columns 8 to 7: target selector specified here
Begin snippet for /p/pixi.toml starting at line 5, column 1

snippet line 5: [target.foo.tasks]
    label at line 5, columns 9 to 11: target selector specified here
diagnostic help: Add 'foo' to the supported platforms

";

#[test]
fn each_warning_is_at_the_label_of_its_last_snippet() {
    let text = "[project]\nplatforms = [\"linux-64\"]\n[tasks]\n\n[target.foo.tasks]\n";
    let found = check(text, WARNINGS);
    let places: Vec<&str> = found.iter().map(|(place, _)| &place[..]).collect();
    assert_eq!(places, ["[project]\nplatforms = [\"linux-64\"]", "foo"]);
    assert!(found.iter().all(|(_, finding)| finding.severity == Severity::Warning));
    assert_eq!(
        found[1].1.message,
        "The target selector 'foo' does not match any of the platforms supported by the \
         workspace: target selector specified here"
    );
}

#[test]
fn a_finding_for_a_changed_line_has_no_place() {
    let text = "[project]\nplatforms = [\"linux-64\"]\n[tasks]\n\n[target.bar.tasks]\n";
    let found = check(text, WARNINGS);
    assert_eq!((found.len(), found[1].1.range.clone()), (2, 0..0));
}

#[test]
fn an_error_in_another_file_names_it() {
    let errors = "Error: Unexpected keys\n    Diagnostic severity: error\n\
                  Begin snippet for /p/lib/pixi.toml starting at line 1, column 1\n\n\
                  snippet line 1: x = 1\n    label at line 1, column 1\n\n";
    let found = check("[workspace]\n", errors);
    assert_eq!(found[0].1.message, "/p/lib/pixi.toml: Unexpected keys");
    assert_eq!(found[0].1.range, 0..0);
}

#[test]
fn a_syntax_error_without_a_place_gets_that_of_the_parser() {
    let errors = "Error: expected a right bracket, found a newline\n    Diagnostic severity: error\n\n\
                  thread 'main' (15247) panicked at library/core/src/io/write.rs:411:17:\n\
                  a formatting trait implementation returned an error\n\
                  note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace\n";
    let text = "[workspace]\n[dependencies\njq = 1\n";
    let found = check(text, errors);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].1.message, "expected a right bracket, found a newline");
    assert_eq!(text[..found[0].1.range.start].lines().count(), 2);
}

#[test]
fn a_crash_of_pixi_is_an_error_too() {
    let system =
        Recorded::default().error("task list", "thread 'main' panicked at x.rs:1:1:\nbad\n");
    let found = now(project().check(FILE, "", &system)).unwrap();
    assert_eq!((found.len(), &found[0].message[..]), (1, "bad"));
    assert!(now(project().check(FILE, "", &Recorded::default())).is_err());
}

#[test]
fn an_error_with_several_lines_stays_whole() {
    let errors = "Error: found no table\n\nSuggestion: run 'pixi init'\n    \
                  Diagnostic severity: error\n\n";
    assert_eq!(check("", errors)[0].1.message, "found no table\n\nSuggestion: run 'pixi init'");
}

#[test]
fn the_variables_of_an_active_environment_are_read() {
    let hook =
        r#"{"environment_variables": {"PATH": "/p/bin:/bin", "A": "1"}, "activation_scripts": []}"#;
    let arguments = "shell-hook --json --frozen --no-install --environment lint";
    let system = Recorded::default().output(arguments, hook);
    let variables = now(project().variables("lint", &system)).unwrap();
    assert_eq!((variables.len(), &variables["PATH"][..]), (2, "/p/bin:/bin"));
    let error = now(project().variables("lint", &Recorded::default().output("shell-hook", "x")));
    assert!(error.unwrap_err().starts_with("the output of pixi shell-hook is unknown"));
}
