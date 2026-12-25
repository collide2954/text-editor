//! The choice of the environment that the code of a project runs in.
#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod session;

use session::Session;
use text_editor_protocol::{Answer, Call, FileId, Problem};

const FILE: FileId = FileId(0);

fn found(folders: &[&str], is_chosen: bool) -> Answer {
    Answer::Environments { folders: folders.iter().map(|&name| name.into()).collect(), is_chosen }
}

fn ask(session: &mut Session) {
    session.press("M-x");
    session.write("choose-env");
    session.press("RET");
    let is_question = |call: &Call| *call == Call::Environments { file: FILE };
    session.last(is_question);
}

fn chosen(session: &Session) -> Option<&str> {
    match &session.calls.last().unwrap().call {
        Call::UseEnvironment { file: FILE, folder } => folder.as_deref(),
        other => panic!("{other:?}"),
    }
}

fn offers(session: &Session) -> Vec<(String, String)> {
    session.editor.offers()
}

#[test]
fn the_prompt_offers_what_the_host_finds() {
    let mut session = Session::with("a");
    ask(&mut session);
    assert_eq!(offers(&session), []);
    session.answer(Ok(found(&[".pixi/envs/default", ".venv"], false)));
    let expected = [(".pixi/envs/default", "in use"), (".venv", "")];
    assert_eq!(offers(&session), expected.map(|(name, detail)| (name.into(), detail.into())));
    session.write("ve");
    session.press("RET");
    assert_eq!(chosen(&session), Some(".venv"));
    session.answer(Ok(found(&[".venv", ".pixi/envs/default"], true)));
    assert_eq!(session.editor.message(), "The project uses .venv");
}

#[test]
fn a_choice_can_be_taken_back() {
    let mut session = Session::with("a");
    ask(&mut session);
    session.answer(Ok(found(&["/other"], true)));
    session.write("auto");
    session.press("RET");
    assert_eq!(chosen(&session), None);
    session.answer(Ok(found(&[], false)));
    let expected = "The project has no environment, so the programs of the path count";
    assert_eq!(session.editor.message(), expected);
}

#[test]
fn any_folder_can_be_chosen_also_before_the_host_answers() {
    let mut session = Session::with("a");
    ask(&mut session);
    let question = session.calls.last().unwrap().id;
    session.write("~/b");
    session.press("RET");
    assert_eq!(chosen(&session), Some("~/b"));
    session.reply(question, Ok(found(&[".venv"], false)));
    assert_eq!(session.editor.prompt(), None);
    session.answer(Err(Problem::NoEnvironment { folder: "/home/b".into() }));
    assert_eq!(session.editor.message(), "There is no environment in /home/b");
}

#[test]
fn a_project_without_environments_says_so() {
    let mut session = Session::with("a");
    ask(&mut session);
    session.answer(Ok(found(&[], false)));
    assert_eq!(session.editor.prompt().unwrap().label, "No environment was found. Folder: ");
    session.press("C-g");
    ask(&mut session);
    session.answer(Err(Problem::NoInterpreter));
    assert_eq!(session.editor.prompt(), None);
    assert_eq!(session.editor.message(), "No active plugin runs code");
    let mut session = Session::new();
    session.press("M-x");
    session.write("choose-environment");
    session.press("RET");
    assert_eq!((session.calls.len(), session.editor.message()), (0, "No file is open"));
}
