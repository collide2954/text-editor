//! Tests of the whole plugin, from the commands of the user to the outputs that Pixi 0.87.0 wrote.
#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod shared;

use std::cell::RefCell;

use shared::Recorded;
use shared::window::{Window, with, with_files};
use text_editor_interface::{Answer, Form, FromPlugin, Place, QuestionId, ToPlugin, ViewId};

const FILE: &str = "/p/src/a.rs";
const MANIFEST: &str = r#"
[workspace]
[dependencies]
jq = ">=1.8"
python = "*"
[feature.lint.dependencies]
jq = "*"
[feature.lint.pypi-dependencies]
ruff = "==0.14"
"#;

const INFO: &str = r#"{"environments_info": [
  {"name": "default", "features": ["default"], "prefix": "/p/.pixi/envs/default", "selected_platform": {}},
  {"name": "lint", "features": ["lint", "default"], "prefix": "/p/.pixi/envs/lint", "selected_platform": {}},
  {"name": "win", "features": ["win"], "prefix": "/p/.pixi/envs/win", "selected_platform": null}
]}"#;

const TASKS: &str = r#"[
  {"environment": "default", "features": [{"name": "default", "tasks": [
    {"name": "test", "cmd": "pytest", "description": "Run the tests", "depends_on": [], "args": null}]}]},
  {"environment": "lint", "features": [{"name": "lint", "tasks": [
    {"name": "test", "cmd": "ruff", "description": null, "depends_on": [], "args": null},
    {"name": "fix", "cmd": "ruff", "description": null, "depends_on": [], "args": [
      {"name": "part", "default": "y", "choices": ["x", "y"]},
      {"name": "count", "default": "1", "choices": null}]}]}]}
]"#;

const DEFAULT: &str = r#"[
  {"name": "libjq", "version": "1.8.2", "build": "h_1", "kind": "conda", "is_explicit": false},
  {"name": "jq", "version": "1.8.2", "build": "h_1", "kind": "conda", "is_explicit": true}
]"#;

const LINT: &str = r#"[
  {"name": "ruff", "version": "0.14", "build": null, "kind": "pypi", "is_explicit": true}
]"#;

/// A project whose environment `default` is installed, and `lint` is not.
fn project() -> Recorded {
    let meta = ["pixi", "jq-1.8.2-h_1.json", "libjq-1.8.2-h_1.json"];
    Recorded::with("/p/pixi.toml", MANIFEST)
        .output("info --json", INFO)
        .output("task list --json", TASKS)
        .output("list --json --frozen --no-install --environment default", DEFAULT)
        .output("list --json --frozen --no-install --environment lint", LINT)
        .folder("/p/.pixi/envs/default/conda-meta", &meta)
}

fn command(window: &Window, command: &str) {
    window.command(command, FILE, Some("/p/.pixi/envs/default"));
}

/// Returns the words of the next command in the terminal.
async fn ran(window: &mut Window) -> String {
    let program = window.ran().await;
    assert_eq!((&*program.name, &*program.folder), ("pixi", "/p"));
    program.arguments.join(" ")
}

const CONSENT: &str = "Let Pixi install and update the environments of p?";

#[tokio::test(start_paused = true)]
async fn a_task_runs_in_the_terminal() {
    with(&project(), async |window| {
        command(window, "pixi-run");
        let rows = window.choices("Run task: ").await;
        let expected =
            ["test | default | Run the tests", "fix | lint | ruff", "test in lint | lint | ruff"];
        assert_eq!(rows, expected);
        window.choose("test");
        assert_eq!(ran(window).await, "run --environment default test");
        window.settle().await;

        // The environment in use is the first one.
        window.command("pixi-run", FILE, Some("/p/.pixi/envs/lint"));
        let rows = window.choices("Run task: ").await;
        assert_eq!(rows[2], "test in default | default | Run the tests");
        window.answer(None);
        window.settle().await;
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn an_installation_needs_one_yes_for_each_project() {
    let stored = RefCell::default();
    with_files(&project(), &stored, async |window| {
        for answer in [None, Some(false), Some(true)] {
            command(window, "pixi-run");
            window.choices("Run task: ").await;
            window.choose("test in lint");
            assert_eq!(window.question().await, (CONSENT.into(), Form::Confirmation));
            window.answer(answer.map(Answer::Confirmed));
            if answer == Some(true) {
                assert_eq!(ran(window).await, "run --environment lint test");
            }
            window.settle().await;
        }
        command(window, "pixi-install");
        let rows = window.choices("Install environment: ").await;
        assert_eq!(rows, ["default | installed | default", "lint | not installed | lint, default"]);
        window.choose("lint");
        assert_eq!(ran(window).await, "install --environment lint", "without a question");
        command(window, "pixi-install");
        window.choices("Install environment: ").await;
        window.choose("default");
        assert_eq!(window.said().await, "The environment default of p is up to date");
    })
    .await;
    // The plugin starts again later.
    let content = String::from_utf8(stored.borrow()["installs.json"].clone()).unwrap();
    assert_eq!(content, r#"["/p"]"#);
    for (content, asks) in [(content.as_str(), false), ("[", true)] {
        stored.borrow_mut().insert("installs.json".into(), content.into());
        with_files(&project(), &stored, async |window| {
            command(window, "pixi-run");
            window.choices("Run task: ").await;
            window.choose("test in lint");
            if asks {
                window.question().await;
            } else {
                window.ran().await;
            }
        })
        .await;
    }
}

#[tokio::test(start_paused = true)]
async fn a_task_asks_for_its_arguments() {
    with(&project(), async |window| {
        command(window, "pixi-run");
        window.choices("Run task: ").await;
        window.choose("fix");
        assert_eq!(window.choices("part: ").await, ["y", "x"], "the default value is first");
        window.choose("x");
        let count = window.question().await;
        assert_eq!(count, ("count: ".into(), Form::Text { initial: "1".into() }));
        window.choose("2");
        window.question().await;
        window.answer(Some(Answer::Confirmed(true)));
        assert_eq!(ran(window).await, "run --environment lint fix x 2");
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn the_search_finds_conda_packages_and_offers_the_text_for_pypi() {
    let output = "jq (2 versions)\n  1.8.2  h_1\n  1.8.1  h_0\njql (1 version)\n  9.0.6  h_0\n";
    let error = "Error: failed to fetch repodata\n    Diagnostic severity: error\n\n";
    let system = project().output("search jq*", output).error("search nu*", error);
    with(&system, async |window| {
        command(window, "pixi-add");
        assert_eq!(window.question().await, ("Add package: ".into(), Form::Search));
        // A new text replaces the one before it, and only the last one starts a search.
        for text in ["j", "jq", "jqx"] {
            window.tell(ToPlugin::Typed { question: QuestionId(1), text: text.into() });
        }
        let (rows, _) = window.search("jq").await;
        assert_eq!(rows, ["jq | 1.8.2", "jql | 9.0.6", "jq from PyPI"]);
        let searches =
            || system.calls.borrow().iter().filter(|call| call.starts_with("search")).count();
        assert_eq!(searches(), 1);
        let (rows, _) = window.search("jq>=1.7").await;
        assert_eq!(rows, ["jq>=1.7 | The newest version is 1.8.2", "jq>=1.7 from PyPI"]);
        let (rows, problem) = window.search("nu").await;
        assert_eq!((rows.len(), &*problem), (0, "failed to fetch repodata"));
        assert_eq!(window.search("-").await, (vec![], String::new()));
        window.search("jq>=1.7").await;
        window.choose("jq>=1.7");
        let rows = window.choices("Add jq>=1.7 to feature: ").await;
        assert_eq!(rows, ["default | default, lint", "lint | lint"]);
        window.choose("default");
        assert_eq!(ran(window).await, "add -- jq>=1.7");

        command(window, "pixi-add");
        window.question().await;
        window.search("jq").await;
        window.choose("jq from PyPI");
        window.choices("Add jq to feature: ").await;
        window.choose("lint");
        assert_eq!(ran(window).await, "add --pypi --feature lint -- jq");
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_package_is_removed_from_its_own_place() {
    with(&project(), async |window| {
        command(window, "pixi-remove");
        let rows = window.choices("Remove package: ").await;
        let expected = [
            "jq | >=1.8 | default",
            "python | * | default",
            "jq in feature lint | * | feature lint",
            "ruff | ==0.14 | feature lint, PyPI",
        ];
        assert_eq!(rows, expected);
        window.choose("jq in feature lint");
        assert_eq!(ran(window).await, "remove --feature lint -- jq");
        command(window, "pixi-remove");
        window.choices("Remove package: ").await;
        window.choose("ruff");
        assert_eq!(ran(window).await, "remove --pypi --feature lint -- ruff");
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn one_package_or_all_of_them_are_updated() {
    with(&project(), async |window| {
        for (name, words) in [("all packages", "update --"), ("ruff", "update -- ruff")] {
            command(window, "pixi-update");
            let rows = window.choices("Update package: ").await;
            assert_eq!(rows, ["all packages", "jq | >=1.8", "python | *", "ruff | ==0.14"]);
            window.choose(name);
            assert_eq!(ran(window).await, words);
        }
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn the_packages_of_the_manifest_are_the_first_in_the_list() {
    let mut system = project();
    with(&system, async |window| {
        command(window, "pixi-packages");
        let rows = window.choices("List packages of environment: ").await;
        assert_eq!(rows, ["default | default", "lint | lint, default"]);
        window.choose("default");
        window.settle().await;
        let keys = [
            "u | update the package | g | read the packages again",
            "d | remove the package | q | close this list",
        ];
        let head = "Package | Version | Source | State";
        let packages =
            ["jq | 1.8.2 | Conda | in the manifest", "libjq | 1.8.2 | Conda | dependency"];
        assert_eq!(window.lines(), [&keys, &["", head], &packages[..]].concat());
        assert_eq!(window.cursor, (4, 2));
        let view = &window.views[&ViewId(1)];
        assert_eq!((&*view.name, &*view.kind), ("*packages*", "pixi-packages"));
        assert_eq!(view.status, "default of p, 2 packages");

        // The same view shows the other environment. A new window gets the view again.
        command(window, "pixi-packages");
        window.choices("List packages of environment: ").await;
        window.choose("lint");
        window.settle().await;
        let expected = "ruff | 0.14 | PyPI | in the manifest, not installed";
        assert_eq!(window.lines()[4..], [expected]);
        assert_eq!(window.views[&ViewId(1)].status, "lint of p, 1 packages, not installed");
        window.views.clear();
        window.tell(ToPlugin::Attached { zone: "UTC".into(), width: 80 });
        window.settle().await;
        assert_eq!(window.lines()[4..], [expected]);
        assert_eq!(window.cursor, (4, 2));
        window.tell(ToPlugin::Resized { width: 40 });
        window.settle().await;
        let keys = ["u | update the package", "d | remove the package"];
        assert_eq!(window.lines()[..2], keys);
        assert_eq!(window.lines()[6..], [expected]);

        // A command in the view belongs to the same project.
        let place = Place { view: ViewId(1), line: 0, item: None, input: None, cursor: None };
        for (command, is_open) in [("pixi-refresh", true), ("pixi-install", false)] {
            let place = Some(place.clone());
            window.tell(ToPlugin::Run { command: command.into(), place });
            if !is_open {
                window.choices("Install environment: ").await;
                window.answer(None);
            }
            window.settle().await;
        }
        window.tell(ToPlugin::Closed { view: ViewId(1) });
        window.tell(ToPlugin::Run { command: "pixi-refresh".into(), place: Some(place) });
        window.settle().await;
    })
    .await;
    system.outputs.retain(|(start, _)| !start.starts_with("list"));
}

/// Runs a command at a line of the list of packages.
fn at_line(window: &Window, command: &str, text: &str) {
    let lines = &window.views[&ViewId(1)].lines;
    let line = lines.iter().position(|line| line.pieces.iter().any(|piece| piece.text == text));
    let line = line.unwrap();
    let place = Place {
        view: ViewId(1),
        line: u32::try_from(line).unwrap(),
        item: lines[line].item,
        input: None,
        cursor: None,
    };
    window.tell(ToPlugin::Run { command: command.into(), place: Some(place) });
}

#[tokio::test(start_paused = true)]
async fn the_package_at_the_cursor_is_updated_or_removed() {
    with(&project(), async |window| {
        command(window, "pixi-packages");
        window.choices("List packages of environment: ").await;
        window.choose("default");
        window.settle().await;
        at_line(window, "pixi-update-package", "libjq");
        assert_eq!(ran(window).await, "update -- libjq");
        window.settle().await;

        for (is_yes, question) in [false, true].map(|yes| (yes, "Remove jq from p (default)?")) {
            at_line(window, "pixi-remove-package", "jq");
            assert_eq!(window.question().await, (question.into(), Form::Confirmation));
            window.answer(Some(Answer::Confirmed(is_yes)));
            if is_yes {
                assert_eq!(ran(window).await, "remove -- jq");
            }
            window.settle().await;
        }
        at_line(window, "pixi-remove-package", "libjq");
        assert_eq!(window.said().await, "pixi.toml does not name libjq");
        for command in ["pixi-remove-package", "pixi-update-package"] {
            at_line(window, command, "Package");
            assert_eq!(window.said().await, "The cursor is not at a package");
        }
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_package_with_more_than_one_place_is_removed_from_the_chosen_one() {
    const PACKAGES: &str = r#"[
      {"name": "jq", "version": "1.8.2", "build": "h_1", "kind": "conda", "is_explicit": true},
      {"name": "My_Tool", "version": "1", "build": null, "kind": "pypi", "is_explicit": true}
    ]"#;
    let manifest = format!("{MANIFEST}my-tool = '*'\n[feature.win.dependencies]\njq = '*'\n");
    let mut system = project();
    system.files.insert("/p/pixi.toml".into(), manifest);
    system.outputs.retain(|(start, _)| !start.ends_with("lint"));
    let list = "list --json --frozen --no-install --environment lint";
    with(&system.output(list, PACKAGES), async |window| {
        command(window, "pixi-packages");
        window.choices("List packages of environment: ").await;
        window.choose("lint");
        window.settle().await;
        // The feature `win` is not in this environment.
        at_line(window, "pixi-remove-package", "jq");
        let rows = window.choices("Remove jq from: ").await;
        assert_eq!(rows, ["default | >=1.8", "feature lint | *"]);
        window.choose("feature lint");
        assert_eq!(window.question().await.0, CONSENT);
        window.answer(Some(Answer::Confirmed(true)));
        assert_eq!(ran(window).await, "remove --feature lint -- jq");
        window.settle().await;
        at_line(window, "pixi-remove-package", "My_Tool");
        assert_eq!(window.question().await.0, "Remove My_Tool from p (feature lint, PyPI)?");
        window.answer(Some(Answer::Confirmed(true)));
        assert_eq!(ran(window).await, "remove --pypi --feature lint -- my-tool");
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn the_reason_of_a_failure_is_shown() {
    with(&project(), async |window| {
        window.command("pixi-run", "/other/a.rs", None);
        assert_eq!(window.said().await, "No Pixi project contains a.rs");
        // The folder of the project itself also belongs to it.
        window.command("pixi-remove", "/p", None);
        window.choices("Remove package: ").await;
    })
    .await;
    with(&Recorded::with("/p/pixi.toml", MANIFEST), async |window| {
        command(window, "pixi-run");
        assert!(window.said().await.starts_with("no pixi for info"));
    })
    .await;
    let empty = Recorded::with("/p/pixi.toml", "[workspace]")
        .output("info --json", INFO)
        .output("task list --json", "[]");
    with(&empty, async |window| {
        for (name, message) in
            [("pixi-run", "p does not define a task"), ("pixi-remove", "p does not name a package")]
        {
            command(window, name);
            assert_eq!(window.said().await, message);
        }
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_new_command_replaces_the_one_before_it() {
    with(&project(), async |window| {
        command(window, "pixi-run");
        window.choices("Run task: ").await;
        command(window, "pixi-remove");
        assert_eq!(window.next().await, FromPlugin::Withdraw { question: QuestionId(1) });
        window.choices("Remove package: ").await;
    })
    .await;
}
