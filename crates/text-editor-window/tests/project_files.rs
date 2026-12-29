#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod session;

use std::time::Duration;

use session::Session;
use text_editor_protocol::{Answer, Call, FileId, Problem};
use text_editor_window::Effect;

const FILES: [&str; 6] = [
    "Cargo.toml",
    "README.md",
    "window/src/editor.rs",
    "window/src/editor/files.rs",
    "window/src/lib.rs",
    "window/tests/files.rs",
];

fn files(paths: &[&str]) -> Answer {
    let paths = paths.iter().map(|path| (*path).to_owned()).collect();
    Answer::ProjectFiles { root: "/work".into(), paths, is_cut: false }
}

/// A session with two files of the project and one of another project, with the prompt open.
fn session() -> Session {
    let mut session = Session::new();
    session.open(FileId(1), "/work/README.md", "");
    session.open(FileId(2), "/other/a.rs", "");
    session.open(FileId(3), "/work/window/src/lib.rs", "");
    session.press("C-x p f");
    session
}

/// The calls for the files of a project.
fn calls(session: &Session) -> Vec<(String, bool)> {
    let own = |call: &Call| match call {
        Call::ProjectFiles { folder, all } => Some((folder.clone(), *all)),
        _ => None,
    };
    session.calls.iter().filter_map(|request| own(&request.call)).collect()
}

/// The match that `RET` opens, and the number of all matches.
fn hint(session: &mut Session) -> Option<(String, usize)> {
    let hint = session.editor.screen(30, 80).hint?;
    Some((format!("{} {}", hint.rest, hint.about).trim_end().to_owned(), hint.count))
}

/// The rows of the pane.
fn list(session: &mut Session) -> Option<Vec<String>> {
    let pane = session.editor.screen(30, 80).documentation?;
    let row = |(row, text): (&text_editor_window::Row, &String)| {
        format!("{} {text}", row.text()).trim_end().to_owned()
    };
    Some(pane.rows.iter().zip(&pane.details).map(row).collect())
}

fn opened(session: &Session) -> Option<String> {
    match &session.calls.last()?.call {
        Call::Open { path } => Some(path.clone()),
        _ => None,
    }
}

#[test]
fn a_file_is_found_from_its_letters() {
    let mut session = session();
    assert_eq!(calls(&session), [("/work/window/src".to_owned(), false)]);
    assert_eq!(hint(&mut session), None);
    session.answer(Ok(files(&FILES)));
    session.write("ed");
    assert_eq!(hint(&mut session), Some(("itor.rs window/src".into(), 3)));
    session.write("fi");
    assert_eq!(hint(&mut session), Some((" \u{2192} files.rs window/src/editor".into(), 1)));
    session.press("RET");
    assert_eq!(opened(&session).as_deref(), Some("/work/window/src/editor/files.rs"));
    assert!(session.editor.prompt().is_none());
}

#[test]
fn the_last_open_file_is_the_first_one() {
    let mut session = session();
    session.answer(Ok(files(&FILES)));
    // The file of the other project and the current one are not among the recent ones.
    assert_eq!(hint(&mut session), Some(("README.md".into(), 6)));
    session.press("TAB");
    let rows = [
        "README.md",
        "Cargo.toml",
        "editor.rs window/src",
        "files.rs window/src/editor",
        "lib.rs window/src",
        "files.rs window/tests",
    ];
    assert_eq!(list(&mut session).unwrap(), rows);
    session.press("RET");
    assert_eq!(session.editor.screen(30, 80).mode.name, "README.md");
}

#[test]
fn a_key_before_the_list_waits_for_it() {
    let mut session = session();
    session.write("ed");
    session.press("RET");
    assert!(session.editor.prompt().is_some());
    session.answer(Ok(files(&FILES)));
    assert_eq!(opened(&session).as_deref(), Some("/work/window/src/editor.rs"));

    session.press("C-g C-x p f");
    session.press("TAB");
    assert_eq!(list(&mut session), None);
    session.answer(Ok(files(&FILES)));
    assert_eq!(list(&mut session).unwrap().len(), 6);

    // A new letter takes the key back.
    session.press("C-g C-x p f RET");
    session.write("e");
    session.answer(Ok(files(&FILES)));
    assert!(session.editor.prompt().is_some());
}

#[test]
fn a_new_host_sends_the_list_after_the_end_of_the_first_one() {
    const REASON: &str = "The host process exited";
    let mut session = session();
    session.write("ed");
    // A host that ends at once does not start again without a key.
    let effects = session.editor.disconnect(REASON, Duration::ZERO);
    assert_eq!(effects, []);
    assert_eq!(hint(&mut session), Some((" The host process exited".into(), 0)));
    session.press("C-g");
    session.effects.clear();
    session.press("C-x p f");
    assert_eq!(session.effects, [Effect::StartHost]);
    session.press("e d RET");
    session.calls.clear();
    let effects = session.editor.disconnect(REASON, Duration::from_mins(1));
    session.take(effects);
    assert_eq!(calls(&session).len(), 1);
    session.write("i");
    session.answer(Ok(files(&FILES)));
    assert_eq!(hint(&mut session), Some(("tor.rs window/src".into(), 2)));
}

#[test]
fn a_key_adds_the_ignored_files() {
    let mut session = session();
    session.answer(Ok(files(&FILES)));
    session.write("debug");
    assert_eq!(hint(&mut session), Some((" M-i adds the ignored files".into(), 0)));
    session.press("M-i");
    assert_eq!(calls(&session).last(), Some(&("/work/window/src".to_owned(), true)));
    assert_eq!(session.editor.prompt().unwrap().label, "File in project (with ignored): ");
    // The old list has no answer for the new one.
    assert_eq!(hint(&mut session), None);
    session.answer(Ok(files(&["README.md", "target/debug/a"])));
    assert_eq!(hint(&mut session), Some((" \u{2192} a target/debug".into(), 1)));
    session.write("x");
    assert_eq!(hint(&mut session), Some((String::new(), 0)));
    session.press("DEL M-i");
    assert_eq!(calls(&session).last(), Some(&("/work/window/src".to_owned(), false)));
    session.answer(Ok(files(&FILES)));
    assert_eq!(hint(&mut session), Some((" M-i adds the ignored files".into(), 0)));
    session.press("RET");
    assert_eq!(session.editor.message(), "No file matches debug");
}

#[test]
fn an_outdated_list_changes_nothing() {
    let mut session = session();
    let first = session.last(|call| matches!(call, Call::ProjectFiles { .. }));
    session.press("M-i");
    let second = session.last(|call| matches!(call, Call::ProjectFiles { .. }));
    session.reply(second, Ok(files(&["a", "b"])));
    session.reply(first, Ok(files(&["a"])));
    assert_eq!(hint(&mut session).unwrap().1, 2);
    session.press("C-g");
    session.reply(second, Ok(files(&FILES)));
    assert!(session.editor.prompt().is_none());
}

#[test]
fn a_folder_without_a_project_is_reported() {
    let mut session = Session::new();
    session.press("C-x p f");
    assert_eq!(calls(&session), [(".".to_owned(), false)]);
    session.answer(Err(Problem::System("/home/me is not in a project".into())));
    assert!(session.editor.prompt().is_none());
    assert_eq!(session.editor.message(), "/home/me is not in a project");
}

#[test]
fn a_list_that_ends_early_tells_so() {
    let mut session = session();
    let paths = vec!["a".to_owned(), "b".to_owned()];
    session.answer(Ok(Answer::ProjectFiles { root: "/work".into(), paths, is_cut: true }));
    session.write("zz");
    assert_eq!(hint(&mut session), Some((" The list ends after 2 files".into(), 0)));
}

#[test]
fn the_list_has_the_best_matches_and_the_number_of_all() {
    let mut session = session();
    let paths: Vec<_> = (0..2000).map(|number| format!("a/{number:04}.txt")).collect();
    session.answer(Ok(Answer::ProjectFiles { root: "/work".into(), paths, is_cut: false }));
    session.write("1999");
    assert_eq!(hint(&mut session), Some((".txt a".into(), 1)));
    session.press("DEL DEL DEL DEL");
    session.write("txt");
    assert_eq!(hint(&mut session).unwrap().1, 2000);
    session.press("TAB C-p");
    assert_eq!(session.editor.screen(30, 80).hint.unwrap().place, 500);
}

#[test]
fn a_path_on_windows_has_its_own_separators() {
    let mut session = Session::new();
    session.open(FileId(1), "C:\\work\\src\\a.rs", "");
    session.open(FileId(2), "C:\\work\\b.rs", "");
    session.press("C-x p f");
    let paths = vec!["b.rs".to_owned(), "src/a.rs".to_owned(), "src/c.rs".to_owned()];
    let files = Answer::ProjectFiles { root: "C:\\work".into(), paths, is_cut: false };
    session.answer(Ok(files));
    assert_eq!(hint(&mut session), Some(("a.rs src".into(), 3)));
    session.write("c");
    session.press("RET");
    assert_eq!(opened(&session).as_deref(), Some("C:\\work\\src\\c.rs"));
}
