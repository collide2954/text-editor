#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod shared;

use std::fs;
use std::path::Path;

use shared::{
    bare, bring, bring_file, environment, go, plugin, python, rust, talk, trust, variant, version,
};
use text_editor_plugin::pack;
use text_editor_protocol::{
    Answer, Call, Event, FileId, FromHost, Kind, Language, Problem, Project, Reply, Span,
};
use text_editor_text::{Change, Edit, Tags};

const FILE: FileId = FileId(0);
const PROGRAM: &str = "text-editor-server-that-is-not-there";
const COMMENTS: &str = "(line_comment) @comment";
const NUMBERS: &str = "(integer_literal) @number";

fn open(folder: &Path, text: &str) -> Call {
    let path = folder.join("a.rs");
    fs::write(&path, text).unwrap();
    Call::Open { path: path.to_str().unwrap().into() }
}

fn answers(said: &[FromHost]) -> Vec<&Result<Answer, Problem>> {
    let replies = said.iter().filter_map(|message| match message {
        FromHost::Reply(Reply { id: 1.., result }) => Some(result),
        _ => None,
    });
    replies.collect()
}

/// The colors at the end, put together as the window does it, and the edits that they belong to.
fn colors(said: &[FromHost]) -> (Vec<Vec<Span>>, u64) {
    let mut all = Vec::new();
    let mut newest = 0;
    for message in said {
        if let FromHost::Event(Event::Colors { edits, first, removed, lines, .. }) = message {
            all.splice(*first..first + removed, lines.iter().cloned());
            newest = *edits;
        }
    }
    (all, newest)
}

fn questions(said: &[FromHost]) -> Vec<&str> {
    let programs = said.iter().filter_map(|message| match message {
        FromHost::Event(Event::Asks { programs, .. }) => Some(programs),
        _ => None,
    });
    programs.flatten().map(String::as_str).collect()
}

fn notices(said: &[FromHost]) -> Vec<&str> {
    let notices = said.iter().filter_map(|message| match message {
        FromHost::Event(Event::Notice(notice)) => Some(notice.as_str()),
        _ => None,
    });
    notices.collect()
}

const fn span(start: u32, end: u32, kind: Kind) -> Span {
    Span { start, end, kind }
}

#[test]
fn a_host_keeps_the_packages_that_it_got() {
    let data = tempfile::tempdir().unwrap();
    let package = rust();
    let [plugins, package_call] = bring(&package);
    let said = talk(data.path(), vec![plugins.clone(), package_call]);
    let lacking = |hashes: &[_]| Ok(Answer::Lacking(hashes.to_vec()));
    assert_eq!(answers(&said), [&lacking(&[version(&package).sha256]), &Ok(Answer::Done)]);
    let said = talk(data.path(), vec![plugins, open(data.path(), "// a")]);
    assert_eq!(answers(&said)[0], &lacking(&[]));
    assert_eq!(colors(&said).0, [[span(0, 4, Kind::Comment)]]);
}

#[test]
fn a_file_gets_the_colors_of_a_plugin_that_comes_later() {
    let data = tempfile::tempdir().unwrap();
    let change = Change::new(vec![Edit::new(0..0, "1;\n")]).unwrap();
    let mut calls = vec![open(data.path(), "// a"), Call::Edit { file: FILE, change }];
    calls.extend(bring(&rust()));
    let said = talk(data.path(), calls);
    let expected = vec![vec![span(0, 1, Kind::Constant)], vec![span(0, 4, Kind::Comment)]];
    assert_eq!(colors(&said), (expected, 1));
    assert_eq!(questions(&said), ["rust-analyzer"]);
}

#[test]
fn a_replaced_text_gets_its_colors() {
    let data = tempfile::tempdir().unwrap();
    let mut calls = bring(&rust()).to_vec();
    calls.push(open(data.path(), "// a\n1;"));
    calls.push(Call::Replace { file: FILE, text: "1;\n\n// a".into(), edits: 5 });
    let change = Change::new(vec![Edit::new(0..0, "\n")]).unwrap();
    calls.push(Call::Edit { file: FILE, change });
    let (number, comment) = (vec![span(0, 1, Kind::Constant)], vec![span(0, 4, Kind::Comment)]);
    let expected = vec![vec![], number, vec![], comment];
    assert_eq!(colors(&talk(data.path(), calls)), (expected, 6));
}

#[test]
fn a_new_version_colors_the_open_files_again() {
    let data = tempfile::tempdir().unwrap();
    let mut calls = bring(&variant("1.0.0", PROGRAM, COMMENTS)).to_vec();
    calls.push(open(data.path(), "// a\n1;"));
    let old = talk(data.path(), calls.clone());
    assert_eq!(colors(&old).0, [vec![span(0, 4, Kind::Comment)], vec![]]);
    calls.extend(bring(&variant("1.0.1", PROGRAM, NUMBERS)));
    let new = talk(data.path(), calls.clone());
    assert_eq!(colors(&new).0, [vec![], vec![span(0, 1, Kind::Constant)]]);
    calls.push(Call::Plugins { active: Vec::new() });
    assert_eq!(colors(&talk(data.path(), calls)).0, [[]; 0]);
}

fn languages(said: &[FromHost]) -> Vec<Option<Language>> {
    let languages = said.iter().filter_map(|message| match message {
        FromHost::Event(Event::Language { language, .. }) => Some(language.clone()),
        _ => None,
    });
    languages.collect()
}

#[test]
fn a_new_version_tells_its_comment_sign_for_the_open_files() {
    let data = tempfile::tempdir().unwrap();
    let mut calls = bring(&bare("1.0.0", None)).to_vec();
    calls.push(open(data.path(), ""));
    calls.extend(bring(&bare("1.0.1", Some("//"))));
    calls.push(Call::Plugins { active: Vec::new() });
    let said = talk(data.path(), calls);
    let rust = |sign: Option<&str>| {
        let (name, comment) = ("Rust".into(), sign.map(Into::into));
        Some(Language { name, comment, ..Language::default() })
    };
    assert_eq!(languages(&said), [rust(None), rust(Some("//")), None]);
}

#[test]
fn a_go_file_has_its_language_and_asks_for_gopls() {
    let data = tempfile::tempdir().unwrap();
    let path = data.path().join("a.go");
    fs::write(&path, "package a\n").unwrap();
    let mut calls = bring(&go()).to_vec();
    calls.push(Call::Open { path: path.to_str().unwrap().into() });
    let said = talk(data.path(), calls);
    let (name, comment, indent) = ("Go".into(), Some("//".into()), Some("\t".into()));
    let language = Language { name, comment, indent, ..Language::default() };
    assert_eq!(languages(&said), [Some(language)]);
    assert_eq!(questions(&said), ["gopls"]);
}

#[test]
fn a_new_version_with_another_program_asks_again() {
    let data = tempfile::tempdir().unwrap();
    let allow =
        |program: &str| Call::Allow { plugin: "rust".into(), programs: vec![program.into()] };
    let mut calls = bring(&variant("1.0.0", PROGRAM, COMMENTS)).to_vec();
    calls.extend([open(data.path(), "1;"), allow(PROGRAM)]);
    calls.extend(bring(&variant("1.0.1", PROGRAM, NUMBERS)));
    let said = talk(data.path(), calls.clone());
    assert_eq!(questions(&said), [PROGRAM]);
    calls.extend(bring(&variant("1.0.2", "sh", NUMBERS)));
    calls.push(allow(PROGRAM));
    let said = talk(data.path(), calls);
    assert_eq!(questions(&said), ["sh"]);
    assert_eq!(answers(&said).last(), Some(&&Err(Problem::UnknownPlugin)));
}

#[test]
fn a_plugin_from_a_file_asks_again_after_each_change() {
    let data = tempfile::tempdir().unwrap();
    let allow = || Call::Allow { plugin: "rust".into(), programs: vec![PROGRAM.into()] };
    let [released, built, changed] =
        [COMMENTS, NUMBERS, ""].map(|rules| variant("1.0.0", PROGRAM, rules));
    let mut calls = bring(&released).to_vec();
    calls.extend([open(data.path(), "1;"), allow()]);
    // The approval of the released plugin does not cover the file.
    calls.extend(bring_file(&built));
    calls.push(allow());
    calls.extend(bring_file(&built));
    let said = talk(data.path(), calls.clone());
    assert_eq!(questions(&said), [PROGRAM; 2]);
    calls.extend(bring_file(&changed));
    // The released plugin keeps its approval.
    calls.extend(bring(&released));
    assert_eq!(questions(&talk(data.path(), calls)), [PROGRAM]);
}

#[test]
fn a_removed_plugin_asks_again_when_it_returns() {
    let data = tempfile::tempdir().unwrap();
    let package = variant("1.0.0", PROGRAM, COMMENTS);
    let mut calls = bring(&package).to_vec();
    calls.extend([
        open(data.path(), "1;"),
        Call::Allow { plugin: "rust".into(), programs: vec![PROGRAM.into()] },
    ]);
    calls.push(Call::Plugins { active: Vec::new() });
    let [active, _] = bring(&package);
    calls.push(active);
    assert_eq!(questions(&talk(data.path(), calls)), [PROGRAM; 2]);
}

#[test]
fn a_python_file_has_its_language_and_one_question_for_both_servers() {
    let data = tempfile::tempdir().unwrap();
    let path = data.path().join("a.py");
    fs::write(&path, "").unwrap();
    let mut calls = bring(&python()).to_vec();
    calls.push(Call::Open { path: path.to_str().unwrap().into() });
    let said = talk(data.path(), calls);
    let is_question = |message: &&FromHost| matches!(message, FromHost::Event(Event::Asks { .. }));
    assert_eq!(said.iter().filter(is_question).count(), 1);
    assert_eq!(questions(&said), ["ty server", "ruff server"]);
    let (name, comment, indent) = ("Python".into(), Some("#".into()), Some("    ".into()));
    let language = Language { name, comment, indent, block: Some(':'), ..Language::default() };
    assert_eq!(languages(&said), [Some(language)]);
}

#[test]
fn a_file_has_the_tags_of_its_own_grammar() {
    for (id, extension, tags) in [
        ("html", "html", Some(Tags::Html)),
        ("javascript", "js", Some(Tags::Jsx)),
        ("typescript", "ts", None),
        ("typescript", "tsx", Some(Tags::Jsx)),
    ] {
        let data = tempfile::tempdir().unwrap();
        let path = data.path().join(format!("a.{extension}"));
        fs::write(&path, "").unwrap();
        let mut calls = bring(&plugin(id)).to_vec();
        calls.push(Call::Open { path: path.to_str().unwrap().into() });
        let said = talk(data.path(), calls);
        let [Some(language)] = &languages(&said)[..] else { panic!("one language") };
        assert_eq!(language.tags, tags, "{extension}");
        let (start, end) = if id == "html" { ("<!--", Some("-->")) } else { ("//", None) };
        let signs = (language.comment.as_deref(), language.comment_end.as_deref());
        assert_eq!(signs, (Some(start), end));
        assert_eq!(questions(&said), [] as [&str; 0]);
    }
}

#[test]
fn a_file_has_the_language_of_its_own_grammar() {
    let toml = ("TOML", Some("#"), "    ", None);
    let json = ("JSON", None, "  ", None);
    let comments = ("JSONC", Some("//"), "  ", None);
    let yaml = ("YAML", Some("#"), "  ", Some(':'));
    for (name, expected) in [
        ("a.toml", toml),
        ("Cargo.lock", toml),
        ("a.json", json),
        ("composer.lock", json),
        ("a.jsonc", comments),
        // The whole name takes precedence over the extension.
        ("tsconfig.json", comments),
        ("a.yml", yaml),
        ("pixi.lock", yaml),
        (".clang-format", yaml),
    ] {
        let data = tempfile::tempdir().unwrap();
        let path = data.path().join(name);
        fs::write(&path, "").unwrap();
        let mut calls = bring(&plugin("toml-json-yaml")).to_vec();
        calls.push(Call::Open { path: path.to_str().unwrap().into() });
        let said = talk(data.path(), calls);
        let [Some(language)] = &languages(&said)[..] else { panic!("one language") };
        let Language { name: own, comment, indent, block, item, block_text, .. } = language;
        let own = (own.as_str(), comment.as_deref(), indent.as_deref().unwrap(), *block);
        assert_eq!(own, expected, "{name}");
        assert_eq!((item.is_some(), block_text.is_empty()), (block.is_some(), block.is_none()));
        assert_eq!(questions(&said), [] as [&str; 0]);
    }
}

#[test]
fn a_quarto_document_is_prose_and_a_rust_file_is_not() {
    let manifest = |id: &str, more: &str| {
        let text = format!("id = '{id}'\nname = 'A'\nversion = '1.0.0'\ninterface = '1'\n{more}\n");
        pack(&[("plugin.toml".to_owned(), text.into_bytes())].into()).unwrap().1
    };
    let packages =
        [manifest("a", "extensions = ['qmd']\nprose = true"), manifest("b", "extensions = ['rs']")];
    let data = tempfile::tempdir().unwrap();
    let active = packages.iter().map(|package| version(package)).collect();
    let mut calls = vec![Call::Plugins { active }];
    calls.extend(packages.map(|bytes| Call::Package { bytes }));
    for name in ["a.qmd", "a.rs"] {
        let path = data.path().join(name);
        fs::write(&path, "").unwrap();
        calls.push(Call::Open { path: path.to_str().unwrap().into() });
    }
    let languages = languages(&talk(data.path(), calls));
    let is_prose = |language: &Option<Language>| language.as_ref().map(|own| own.is_prose);
    assert_eq!(languages.iter().map(is_prose).collect::<Vec<_>>(), [Some(true), Some(false)]);
}

#[test]
fn a_whole_name_takes_precedence_over_the_extension_of_another_plugin() {
    let named = |id: &str, files: &str| {
        let manifest =
            format!("id = '{id}'\nname = '{id}'\nversion = '1.0.0'\ninterface = '1'\n{files}\n");
        pack(&[("plugin.toml".to_owned(), manifest.into_bytes())].into()).unwrap().1
    };
    let packages = [
        named("first", "extensions = ['lock', 'json']"),
        named("second", "extensions = ['json']\nfilenames = ['a.lock', 'Makefile']"),
    ];
    let data = tempfile::tempdir().unwrap();
    let active = packages.iter().map(|package| version(package)).collect();
    let mut calls = vec![Call::Plugins { active }];
    calls.extend(packages.map(|bytes| Call::Package { bytes }));
    // On Windows, two names in a folder cannot differ only in their case.
    for name in ["a.lock", "b.lock", "a.json", "Makefile", "other/makefile"] {
        let path = data.path().join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "").unwrap();
        calls.push(Call::Open { path: path.to_str().unwrap().into() });
    }
    let said = talk(data.path(), calls);
    let own = languages(&said).into_iter().flatten().map(|language| language.name);
    assert_eq!(own.collect::<Vec<_>>(), ["second", "first", "first", "second"]);
}

#[test]
fn a_new_version_repeats_a_question_without_an_answer() {
    let data = tempfile::tempdir().unwrap();
    let mut calls = bring(&variant("1.0.0", PROGRAM, COMMENTS)).to_vec();
    calls.push(open(data.path(), "1;"));
    calls.extend(bring(&variant("1.0.1", PROGRAM, NUMBERS)));
    assert_eq!(questions(&talk(data.path(), calls)), [PROGRAM; 2]);
}

#[test]
fn a_package_that_nobody_wants_is_not_used() {
    let data = tempfile::tempdir().unwrap();
    let [_, package] = bring(&rust());
    let said = talk(data.path(), vec![package, open(data.path(), "// a")]);
    assert_eq!(answers(&said)[0], &Ok(Answer::Done));
    assert_eq!(colors(&said).0, [[]; 0]);
}

#[test]
fn a_package_that_does_not_fit_is_refused() {
    let data = tempfile::tempdir().unwrap();
    let mut wrong = version(&rust());
    wrong.id = "other".into();
    let mut damaged = version(&rust());
    damaged.sha256 = text_editor_plugin::sha256(b"damaged");
    for (version, bytes, reason) in [
        (wrong, rust(), "its package contains the plugin rust"),
        (damaged, b"damaged".to_vec(), "is damaged"),
    ] {
        let calls = vec![
            Call::Plugins { active: vec![version] },
            Call::Package { bytes },
            open(data.path(), "// a"),
        ];
        let said = talk(data.path(), calls);
        assert!(notices(&said)[0].contains(reason), "{said:?}");
        assert_eq!(colors(&said).0, [[]; 0]);
    }
}

#[test]
fn a_selected_environment_applies_to_its_project() {
    let data = tempfile::tempdir().unwrap();
    let project = dunce::canonicalize(data.path()).unwrap().join("project");
    environment(&project.join(".venv"));
    environment(&project.join("other"));
    // The folder with `.venv` is the project folder also without a build file.
    let inner = project.join("docs/a.txt");
    fs::create_dir(inner.parent().unwrap()).unwrap();
    fs::write(&inner, "").unwrap();
    let inner = Call::Open { path: inner.to_str().unwrap().into() };
    let (ask, bring) = (Call::Environments { file: FILE }, bring(&python()));
    let choose = |folder: &str| Call::UseEnvironment { file: FILE, folder: Some(folder.into()) };
    let found = |folders: &[&str], is_chosen| {
        let folders = folders.iter().map(|&folder| folder.to_owned()).collect();
        Ok(Answer::Environments { folders, is_chosen })
    };
    let nothing = project.join("nothing").display().to_string();
    let talk = |calls: &[Call]| {
        let said = talk(data.path(), [std::slice::from_ref(&inner), calls].concat());
        answers(&said)[1..].iter().map(|&answer| answer.clone()).collect::<Vec<_>>()
    };

    assert_eq!(talk(std::slice::from_ref(&ask)), [found(&[".venv"], false)]);
    let folder = project.to_str().unwrap().to_owned();
    let untrusted = Project { folder: folder.clone(), has_subfolders: true };
    let trust = trust(&project);
    let calls = [ask.clone(), choose("other"), trust, choose("nothing"), choose("other")];
    let calls = [&bring[..], &calls].concat();
    let expected = [
        found(&[".venv"], false),
        Err(Problem::NotTrusted {
            project: untrusted,
            program: "Programs of the environment".into(),
        }),
        Ok(Answer::Path(folder)),
        Err(Problem::NoEnvironment { folder: nothing }),
        found(&["other", ".venv"], true),
    ];
    assert_eq!(talk(&calls)[2..], expected);
    let back = Call::UseEnvironment { file: FILE, folder: None };
    let expected = [found(&["other", ".venv"], true), found(&[".venv"], false)];
    assert_eq!(talk(&[bring[0].clone(), ask, back])[1..], expected);
}

#[test]
fn a_project_without_a_plugin_has_environments_too() {
    let data = tempfile::tempdir().unwrap();
    let project = dunce::canonicalize(data.path()).unwrap().join("project");
    let inner = project.join("docs/a.txt");
    for folder in ["docs", ".pixi/envs/default/conda-meta", ".pixi/envs/lint/conda-meta"] {
        fs::create_dir_all(project.join(folder)).unwrap();
    }
    fs::write(project.join("pixi.toml"), "").unwrap();
    fs::write(&inner, "").unwrap();
    let folders = |names: &[&str]| names.iter().map(|name| pixi(name)).collect::<Vec<_>>();
    let choose = Call::UseEnvironment { file: FILE, folder: Some(pixi("lint")) };
    let calls = vec![
        Call::Open { path: inner.to_str().unwrap().into() },
        Call::Environments { file: FILE },
        choose.clone(),
        trust(&project),
        choose,
    ];
    let said = talk(data.path(), calls);
    let folder = project.to_str().unwrap().to_owned();
    let untrusted = Project { folder: folder.clone(), has_subfolders: true };
    let program = "Programs of the environment".into();
    let expected = [
        Ok(Answer::Environments { folders: folders(&["default", "lint"]), is_chosen: false }),
        Err(Problem::NotTrusted { project: untrusted, program }),
        Ok(Answer::Path(folder)),
        Ok(Answer::Environments { folders: folders(&["lint", "default"]), is_chosen: true }),
    ];
    assert_eq!(answers(&said)[1..], expected.iter().collect::<Vec<_>>());
}

fn pixi(environment: &str) -> String {
    Path::new(".pixi").join("envs").join(environment).display().to_string()
}
