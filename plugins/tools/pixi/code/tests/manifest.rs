//! Completion, definitions and dependencies in the text of a manifest.
#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod shared;

use proptest::prelude::*;
use shared::{Recorded, now};
use wasm_plugin_pixi::{Completion, Dependency, Group, Manifest, Project, Source, Table};

const FILE: &str = "/p/pixi.toml";

const TEXT: &str = r#"[workspace]
channels = ["conda-forge", { channel = "https://prefix.dev/own" }]
platforms = ["linux-64"]

[tasks]
build = "make"
test = { cmd = "pytest", depends-on = ["build"] }
all = [{ task = "test", environment = "ci" }]

[target.win.tasks]
build = "nmake"

[dependencies]
jq = ">=1.8,<2"

[feature.lint.dependencies]
ruff = { version = "0.9.*" }
[feature.lint.tasks.check]
cmd = "ruff check"
[feature.lint.target.osx-arm64.pypi-dependencies]
six = "*"

[environments]
ci = { features = ["lint"], solve-group = "main" }
lint = ["lint"]

[environments.own.host-dependencies]
cmake = "*"
"#;

/// Splits a text at the mark `|`.
fn split(text: &str) -> (String, usize) {
    let offset = text.find('|').unwrap();
    (text.replacen('|', "", 1), offset)
}

fn completion(file: &str, marked: &str, system: &Recorded) -> Option<Completion> {
    let (text, offset) = split(marked);
    let manifest = Manifest::read(file, &text);
    let project = now(Project::of(file, &Recorded::with(file, "[tool.pixi.workspace]"))).unwrap();
    now(project.complete(&manifest, offset, system)).unwrap()
}

/// Returns the text after the choice of the first candidate, and all labels.
fn complete(file: &str, marked: &str) -> Option<(String, Vec<String>)> {
    let Completion { range, items, .. } = completion(file, marked, &Recorded::default())?;
    let (mut text, _) = split(marked);
    text.replace_range(range, &items.first()?.text);
    Some((text, items.into_iter().map(|item| item.label).collect()))
}

/// Completes at the end of `TEXT`.
fn at_end(marked: &str) -> Vec<String> {
    complete(FILE, &format!("{TEXT}{marked}")).map_or_default(|(_, labels)| labels)
}

/// Returns the lines of the definitions, counted from 1, and checks the name.
fn definitions(file: &str, marked: &str, name: &str) -> Vec<usize> {
    let (text, offset) = split(marked);
    let found = Manifest::read(file, &text).definitions(offset);
    let line = |place: std::ops::Range<usize>| {
        assert_eq!(&text[place.clone()], name);
        text[..place.start].lines().count() + usize::from(text[..place.start].ends_with('\n'))
    };
    found.into_iter().map(line).collect()
}

#[test]
fn a_task_is_completed_where_another_one_needs_it() {
    assert_eq!(at_end("[tasks.x]\ndepends-on = [\"|\"]"), ["build", "test", "all", "check"]);
    assert_eq!(at_end("[tasks.x]\ndepends-on = \"b|\"").len(), 4);
    assert_eq!(at_end("[tasks]\nx = [{ task = \"|\" }]").len(), 4);
    assert_eq!(at_end("[tasks]\nx = { depends-on = [{ task = '|' }] }").len(), 4);
    assert_eq!(at_end("[feature.a.target.win.tasks]\nx = { depends-on = [\"|\"] }").len(), 4);
    assert_eq!(at_end("[environments.a.tasks]\nx = { depends-on = [\"|\"] }").len(), 4);
}

#[test]
fn a_task_does_not_depend_on_itself() {
    assert_eq!(at_end("[tasks]\nbuild = { depends-on = [\"|\"] }"), ["test", "all", "check"]);
}

#[test]
fn the_command_of_a_task_is_its_detail() {
    let marked = format!("{TEXT}[tasks.x]\ndepends-on = [\"|\"]");
    let found = completion(FILE, &marked, &Recorded::default()).unwrap();
    let details: Vec<&str> = found.items.iter().map(|item| item.detail.as_str()).collect();
    assert_eq!(details, ["make", "pytest", "", "ruff check"]);
}

#[test]
fn a_name_gets_the_quotes_that_are_missing() {
    let text = |marked: &str| complete(FILE, marked).unwrap().0;
    let start = "[tasks]\na = \"x\"\n[tasks.b]\n";
    assert_eq!(text(&format!("{start}depends-on = [|]")), format!("{start}depends-on = [\"a\"]"));
    assert_eq!(text(&format!("{start}depends-on = |")), format!("{start}depends-on = \"a\""));
    assert_eq!(text(&format!("{start}depends-on = [q|]")), format!("{start}depends-on = [\"a\"]"));
    assert_eq!(text(&format!("{start}depends-on = ['q|']")), format!("{start}depends-on = ['a']"));
    let list = "depends-on = [\n  \"a\",\n  ";
    assert_eq!(text(&format!("{start}{list}|\n]")), format!("{start}{list}\"a\"\n]"));
}

#[test]
fn features_and_environments_are_completed() {
    assert_eq!(at_end("[environments.x]\nfeatures = [\"|\"]"), ["lint"]);
    assert_eq!(
        complete(FILE, &TEXT.replace("ci = {", "ab = [\"|\"]\nci = {")).unwrap().1,
        ["lint"]
    );
    assert_eq!(at_end("[environments.x]\nsolve-group = \"|\""), ["main"]);
    assert_eq!(at_end("[feature.|"), ["lint"]);
    assert_eq!(at_end("[feature.l|.tasks]"), ["lint"]);
    let environments = ["ci", "lint", "own", "default"];
    assert_eq!(at_end("[tasks]\nx = { default-environment = \"|\" }"), environments);
    assert_eq!(at_end("[tasks]\nx = [{ task = \"a\", environment = \"|\" }]"), environments);
}

#[test]
fn a_feature_whose_name_needs_quotes_gets_them_as_a_key() {
    let text = "[feature.'a.b'.tasks]\n";
    let (completed, _) = complete(FILE, &format!("{text}[feature.|]")).unwrap();
    assert_eq!(completed, format!("{text}[feature.\"a.b\"]"));
    let (completed, _) = complete(FILE, &format!("{text}[feature.\"|\"]")).unwrap();
    assert_eq!(completed, format!("{text}[feature.\"a.b\"]"));
}

#[test]
fn channels_come_from_the_file_and_the_manual() {
    let expected =
        ["conda-forge", "https://prefix.dev/own", "bioconda", "robostack", "nvidia", "pytorch"];
    assert_eq!(at_end("[feature.x]\nchannels = [\"|\"]"), expected);
    assert_eq!(at_end("[feature.x]\nchannels = [{ channel = \"|\" }]"), expected);
}

#[test]
fn a_package_name_starts_a_search() {
    let output = "num-utils (1 version)\n  0.5 h_0 [noarch] conda-forge\n\n\
                  numpy (2 versions)\n  2.4.0 py_0 [linux-64] conda-forge\n  \
                  ... and 1 more version (use -l to show more)\n";
    let system = Recorded::default().output("search num*", output);
    let tables = [
        "dependencies",
        "feature.a.host-dependencies",
        "feature.a.target.win.dependencies",
        "environments.a.dependencies",
        "constraints",
        "package.run-dependencies",
        "package.target.linux.host-dependencies",
        "workspace.dependencies",
    ];
    for table in tables {
        for rest in ["|", "|\n", "| = \"*\"\n", "|\nz = 1"] {
            let marked = format!("[{table}]\nnum{rest}");
            let found = completion(FILE, &marked, &system).unwrap();
            let rows: Vec<_> =
                found.items.iter().map(|item| (&item.label[..], &item.detail[..])).collect();
            assert_eq!(rows, [("num-utils", "0.5"), ("numpy", "2.4.0")], "{marked}");
            let start = table.len() + 3;
            assert_eq!((found.range, found.is_partial), (start..start + 3, true));
        }
    }
    assert!(system.calls.borrow().iter().all(|call| call.contains("--limit-packages 50")));
}

#[test]
fn only_the_name_of_a_conda_package_starts_a_search() {
    let system = Recorded::default();
    for marked in [
        "[pypi-dependencies]\nnum|",
        "[feature.a.pypi-constraints]\nnum|",
        "[dependencies]\nn|",
        "[dependencies]\n\"--x|\" = 1",
        "[dependencies]\nnumpy = { ver| }",
        "[dependencies]\nnumpy = \"num|\"",
        "[workspace]\nnum|",
        "[package.extra-dependencies]\nnum|",
        "[dependencies]\n# num|",
    ] {
        let found = completion(FILE, marked, &system);
        assert!(found.is_none_or(|found| found.items.is_empty()), "{marked}");
    }
    assert_eq!(*system.calls.borrow(), [""; 0]);
}

#[test]
fn other_places_have_no_candidates() {
    for marked in [
        "|",
        "[tasks]\nb|",
        "[tasks]\na = \"b|\"",
        "[tasks]\na = { cmd = \"|\" }",
        "[tasks.a]\ndepends-on = [\"b\" |]",
        "[tasks.a]\ndepends-on = [\"b\"]|",
        "[tasks.a]\ndepends-on = |[\"b\"]",
        "[tasks.a]\ndepends-on = [|\"b\"]",
        "[tasks.a]\ndepends-on = [ # |\n]",
        "[tasks.a]\ndepends-on = [1|]",
        "[workspace]\nname = \"|\"",
    ] {
        assert_eq!(complete(FILE, marked), None, "{marked}");
    }
}

#[test]
fn names_after_an_open_bracket_are_found() {
    let marked =
        "[tasks.x]\ndepends-on = [\"|\n\n[tasks.y]\ncmd = \"y\"\n[feature.f.tasks]\nz = \"z\"";
    assert_eq!(complete(FILE, marked).unwrap().1, ["y", "z"]);
    let marked = "[tasks]\nx = { depends-on = [|\n\n[feature.f.tasks]\nz = \"z\"";
    assert_eq!(complete(FILE, marked).unwrap().1, ["z"]);
}

#[test]
fn a_name_that_needs_escapes_is_left_out() {
    let marked = "[tasks]\n\"a\\\"b\" = \"x\"\nc = \"x\"\nd = { depends-on = [\"|\"] }";
    assert_eq!(complete(FILE, marked).unwrap().1, ["c"]);
}

#[test]
fn a_pyproject_has_its_tables_under_tool_pixi() {
    let file = "/p/pyproject.toml";
    let text = "[project]\nname = \"p\"\n[project.optional-dependencies]\nextra = [\"six\"]\n\
                [dependency-groups]\ndev = [\"iniconfig\"]\n\
                [tool.pixi.feature.lint.tasks]\ncheck = \"ruff\"\n";
    let labels = |marked: &str| complete(file, &format!("{text}{marked}")).map(|(_, all)| all);
    let features = labels("[tool.pixi.environments]\na = [\"|\"]").unwrap();
    assert_eq!(features, ["extra", "dev", "lint"]);
    assert_eq!(labels("[tool.pixi.tasks]\na = { depends-on = \"|\" }").unwrap(), ["check"]);
    assert_eq!(labels("[tool.other.environments]\na = [\"|\"]"), None);
    assert_eq!(labels("[environments]\na = [\"|\"]"), None);
    assert_eq!(
        definitions(file, &format!("{text}[tool.pixi.environments]\na = [\"d|ev\"]"), "dev"),
        [6]
    );
}

#[test]
fn a_definition_is_the_key_of_a_task_feature_or_environment() {
    let at = |from: &str, to: &str, name| definitions(FILE, &TEXT.replacen(from, to, 1), name);
    assert_eq!(at("depends-on = [\"build", "depends-on = [\"bu|ild", "build"), [6, 11]);
    assert_eq!(at("task = \"test", "task = \"|test", "test"), [7]);
    assert_eq!(at("environment = \"ci", "environment = \"ci|", "ci"), [24]);
    assert_eq!(at("features = [\"lint", "features = [\"li|nt", "lint"), [16]);
    assert_eq!(at("lint = [\"lint", "lint = [\"li|nt", "lint"), [16]);
    assert_eq!(at("[feature.lint", "[feature.l|int", "lint"), [16]);
    assert_eq!(at("ruff = {", "ru|ff = {", "ruff"), [0; 0]);
    assert_eq!(at("cmd = \"pytest", "cmd = \"py|test", "pytest"), [0; 0]);
    assert_eq!(at("solve-group = \"main", "solve-group = \"ma|in", "main"), [0; 0]);
}

#[test]
fn the_definition_in_the_same_table_is_first() {
    let text = "[tasks]\na = \"1\"\n[feature.f.tasks]\na = \"2\"\nb = { depends-on = [\"|a\"] }";
    assert_eq!(definitions(FILE, text, "a"), [4, 2]);
}

#[test]
fn dependencies_have_the_options_of_their_table() {
    let dependency =
        |name: &str, requirement: &str, source, table, group, platform: Option<&str>| Dependency {
            name: name.into(),
            requirement: Some(requirement.into()),
            source,
            table,
            group,
            platform: platform.map(str::to_owned),
        };
    let lint = || Group::Feature("lint".into());
    let own = Group::Environment("own".into());
    let (conda, run) = (Source::Conda, Table::Run);
    assert_eq!(
        Manifest::read(FILE, TEXT).dependencies(),
        [
            dependency("jq", ">=1.8,<2", conda, run, Group::Default, None),
            dependency("ruff", "0.9.*", conda, run, lint(), None),
            dependency("six", "*", Source::PyPi, run, lint(), Some("osx-arm64")),
            dependency("cmake", "*", conda, Table::Host, own, None),
        ]
    );
}

#[test]
fn a_pyproject_has_dependencies_outside_the_tables_of_pixi() {
    let text = "[project]\ndependencies = [\"six\", \"ruamel.yaml >= 1; python_version > '3'\"]\n\
                [dependency-groups]\ndev = [\"a[b]==2\", { include-group = \"x\" }]\n\
                [tool.pixi.dependencies.python]\nversion = \"3.13.*\"\n";
    let found = Manifest::read("/p/pyproject.toml", text).dependencies();
    let rows: Vec<_> =
        found.iter().map(|one| (&one.name[..], one.requirement.as_deref(), &one.group)).collect();
    let dev = Group::Feature("dev".into());
    assert_eq!(
        rows,
        [
            ("six", None, &Group::Default),
            ("ruamel.yaml", Some(">= 1; python_version > '3'"), &Group::Default),
            ("a", Some("[b]==2"), &dev),
            ("python", Some("3.13.*"), &Group::Default),
        ]
    );
}

#[test]
fn a_pyproject_without_pixi_is_not_for_pixi() {
    let is_for_pixi = |file, text| Manifest::read(file, text).is_for_pixi();
    assert!(!is_for_pixi("/p/pyproject.toml", "[project]\n[tool.ruff]"));
    assert!(is_for_pixi("/p/pyproject.toml", "[tool.pixi.workspace]"));
    assert!(is_for_pixi("/p/pyproject.toml", "[tool]\npixi.workspace.name = 1"));
    assert!(is_for_pixi("/p/pixi.toml", ""));
}

#[test]
fn a_text_with_deep_brackets_does_not_exceed_the_stack() {
    for part in ["[", "{a=", "[a.", "a."] {
        let text = format!("[tasks]\na = {}", part.repeat(100_000));
        let manifest = Manifest::read(FILE, &text);
        assert_eq!(manifest.definitions(text.len()), []);
    }
}

proptest! {
    #[test]
    fn each_place_of_each_text_can_be_completed(
        parts in prop::collection::vec(prop::sample::select(vec![
            "[", "]", "{", "}", "\"", "'", "\"\"\"", ",", "=", ".", "\n", " ", "#", "é", "1",
            "tasks", "depends-on", "feature", "[tasks]\n", "[feature.a.tasks]\n", "a", "\\", "\r\n",
            "a = { depends-on = [", "[environments]\n", "tool.pixi.", "dependencies", "[[", "]]",
        ]), 0..40),
    ) {
        let text = parts.concat();
        let project = now(Project::of(FILE, &Recorded::with(FILE, ""))).unwrap();
        for file in [FILE, "/p/pyproject.toml"] {
            let manifest = Manifest::read(file, &text);
            manifest.dependencies();
            for offset in (0..=text.len()).filter(|&offset| text.is_char_boundary(offset)) {
                for place in manifest.definitions(offset) {
                    prop_assert!(text.get(place).is_some());
                }
                if let Ok(Some(found)) = now(project.complete(&manifest, offset, &Recorded::default())) {
                    prop_assert!(text.get(found.range.clone()).is_some());
                    prop_assert!(found.range.start <= offset && offset <= found.range.end);
                }
            }
        }
    }
}
