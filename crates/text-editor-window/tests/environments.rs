//! The selection of the environment for a project.
#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod session;

use session::Session;
use text_editor_protocol::{Answer, Call, FileId, Problem, Project};

const FILE: FileId = FileId(0);

fn found(folders: &[&str], is_chosen: bool) -> Answer {
    Answer::Environments { folders: folders.iter().map(|&name| name.into()).collect(), is_chosen }
}

fn ask(session: &mut Session) {
    session.press("M-x");
    session.write("select-env");
    session.press("RET");
    let is_question = |call: &Call| *call == Call::Environments { file: FILE };
    session.last(is_question);
}

fn selected(session: &Session) -> Option<&str> {
    match &session.calls.last().unwrap().call {
        Call::UseEnvironment { file: FILE, folder } => folder.as_deref(),
        other => panic!("{other:?}"),
    }
}

fn offers(session: &Session) -> Vec<(String, String)> {
    session.editor.offers()
}

#[test]
fn the_prompt_lists_the_environments_of_the_project() {
    let mut session = Session::with("a");
    ask(&mut session);
    assert_eq!(offers(&session), []);
    session.answer(Ok(found(&[".pixi/envs/default", ".venv"], false)));
    let expected = [(".pixi/envs/default", "in use"), (".venv", "")];
    assert_eq!(offers(&session), expected.map(|(name, detail)| (name.into(), detail.into())));
    session.write("ve");
    session.press("RET");
    assert_eq!(selected(&session), Some(".venv"));
    session.answer(Ok(found(&[".venv", ".pixi/envs/default"], true)));
    assert_eq!(session.editor.message(), "The project uses the environment .venv");
}

#[test]
fn a_selection_can_be_removed() {
    let mut session = Session::with("a");
    ask(&mut session);
    session.answer(Ok(found(&["/other"], true)));
    session.write("auto");
    session.press("RET");
    assert_eq!(selected(&session), None);
    session.answer(Ok(found(&[], false)));
    let expected = "No environment in the project, so it uses the programs in PATH";
    assert_eq!(session.editor.message(), expected);
}

#[test]
fn any_folder_can_be_typed_before_the_response() {
    let mut session = Session::with("a");
    ask(&mut session);
    let question = session.calls.last().unwrap().id;
    session.write("~/b");
    session.press("RET");
    assert_eq!(selected(&session), Some("~/b"));
    session.reply(question, Ok(found(&[".venv"], false)));
    assert_eq!(session.editor.prompt(), None);
    session.answer(Err(Problem::NoEnvironment { folder: "/home/b".into() }));
    assert_eq!(session.editor.message(), "/home/b is not a Python environment");
}

#[test]
fn a_project_without_environments_needs_a_folder() {
    let mut session = Session::with("a");
    ask(&mut session);
    session.answer(Ok(found(&[], false)));
    assert_eq!(session.editor.prompt().unwrap().label, "No environment found. Folder: ");
    session.press("C-g");
    ask(&mut session);
    session.answer(Err(Problem::NoInterpreter));
    assert_eq!(session.editor.prompt(), None);
    assert_eq!(session.editor.message(), "No active plugin can run code from this file");
    let mut session = Session::new();
    session.press("M-x");
    session.write("select-environment");
    session.press("RET");
    assert_eq!((session.calls.len(), session.editor.message()), (0, "No file is open"));
}

#[test]
fn a_yes_to_the_project_selects_the_environment_that_waited() {
    let mut session = Session::with("a");
    ask(&mut session);
    session.write("/b");
    session.press("RET");
    let project = Project { folder: "/work".into(), has_subfolders: true };
    let program = "python".into();
    session.answer(Err(Problem::NotTrusted { project: project.clone(), program }));
    assert!(session.editor.screen(20, 100).bottom.starts_with("Trust the project work?"));
    session.press("C-c y");
    let trust = &session.calls[session.calls.len() - 2].call;
    assert_eq!(*trust, Call::Trust { project });
    assert_eq!(selected(&session), Some("/b"));
}
