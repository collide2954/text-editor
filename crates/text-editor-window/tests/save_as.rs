#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod session;

use std::time::Duration;

use session::Session;
use session::listing::{listed, listing};
use text_editor_protocol::{Answer, Call, FileId, Problem};
use text_editor_window::Effect;

const B: FileId = FileId(1);
const NEW: FileId = FileId(2);

fn input(session: &Session) -> &str {
    &session.editor.prompt().unwrap().input
}

fn save_as(file: Option<FileId>, path: &str, text: &str, overwrite: bool) -> Call {
    Call::SaveAs { file, path: path.into(), text: text.into(), overwrite }
}

fn opened(path: &str, text: &str) -> Answer {
    Answer::Opened { file: NEW, path: path.into(), text: text.into() }
}

/// `/a.rs` and a changed `/src/b.rs`, which is shown.
fn two_files() -> Session {
    let mut session = Session::with("one");
    session.open(B, "/src/b.rs", "two");
    session.press("x");
    session.calls.clear();
    session
}

/// Returns the calls, without the ones for the completion of the path.
fn calls(session: &Session) -> Vec<&Call> {
    let calls = session.calls.iter().map(|request| &request.call);
    calls.filter(|call| !matches!(call, Call::List { .. })).collect()
}

/// Types a path into the prompt of `C-x C-w`.
fn ask_for(session: &mut Session, typed: &str) {
    session.press("C-x C-w");
    session.write(typed);
    session.press("RET");
}

#[test]
fn a_file_goes_on_under_its_new_name() {
    let mut session = two_files();
    session.press("C-x C-w");
    let prompt = session.editor.prompt().unwrap();
    assert_eq!((prompt.label.as_str(), prompt.input.as_str()), ("Save as: ", "/src/"));
    session.write("c.rs");
    session.press("RET");
    let call = save_as(Some(B), "/src/c.rs", "xtwo", false);
    assert_eq!(calls(&session), [&call]);
    session.answer(Ok(opened("/src/c.rs", "xtwo")));
    assert_eq!(session.editor.message(), "Saved /src/c.rs");
    assert_eq!((session.editor.name(), session.editor.is_modified()), ("c.rs", false));
    assert_eq!(calls(&session)[1..], [&Call::Close { file: B }]);
    assert!(session.editor.prompt().is_none());
    session.press("C-z");
    assert_eq!((session.text().as_str(), session.editor.is_modified()), ("two", true));
    assert!(matches!(session.calls.last().unwrap().call, Call::Edit { file: NEW, .. }));
}

#[test]
fn a_second_full_path_or_a_home_folder_replaces_the_folder() {
    for (typed, path) in [("~/c.rs", "~/c.rs"), ("/tmp/c.rs", "/tmp/c.rs"), ("d/c", "/src/d/c")] {
        let mut session = two_files();
        ask_for(&mut session, typed);
        assert_eq!(calls(&session), [&save_as(Some(B), path, "xtwo", false)]);
    }
}

#[test]
fn keys_do_not_answer_a_question_that_does_not_show_yet() {
    let mut session = two_files();
    ask_for(&mut session, "c.rs");
    session.press("y n");
    session.answer(Err(Problem::Exists));
    let label = &session.editor.prompt().unwrap().label;
    assert_eq!(label, "c.rs exists. Overwrite it? (y/n) ");
    assert_eq!(calls(&session).len(), 1);
    session.press("y");
    let call = save_as(Some(B), "/src/c.rs", "xtwo", true);
    assert_eq!(session.calls.last().unwrap().call, call);
    session.answer(Ok(opened("/src/c.rs", "xtwo")));
    assert_eq!((session.editor.name(), session.text().as_str()), ("c.rs", "xtwo"));
}

#[test]
fn a_no_keeps_the_file_under_its_old_name() {
    let mut session = two_files();
    ask_for(&mut session, "c.rs");
    session.answer(Err(Problem::Exists));
    session.press("n");
    assert_eq!((calls(&session).len(), session.editor.prompt()), (1, None));
    assert_eq!((session.editor.name(), session.editor.is_modified()), ("b.rs", true));
}

#[test]
fn typing_after_a_canceled_wait_is_sent_to_the_new_file() {
    let mut session = two_files();
    ask_for(&mut session, "c.rs");
    let save = session.last(|call| matches!(call, Call::SaveAs { .. }));
    session.press("C-g y");
    session.reply(save, Ok(opened("/src/c.rs", "xtwo")));
    assert_eq!((session.editor.name(), session.text().as_str()), ("c.rs", "xytwo"));
    assert!(session.editor.is_modified());
    let new = |call: &Call| matches!(call, Call::Edit { file: NEW, .. });
    assert_eq!(calls(&session).into_iter().filter(|call| new(call)).count(), 1);
}

#[test]
fn a_canceled_wait_does_not_ask_about_an_existing_file() {
    let mut session = two_files();
    ask_for(&mut session, "c.rs");
    let save = session.last(|call| matches!(call, Call::SaveAs { .. }));
    session.press("C-g");
    session.reply(save, Err(Problem::Exists));
    assert_eq!(session.editor.message(), "The file already exists");
    assert_eq!((session.editor.name(), session.editor.prompt()), ("b.rs", None));
}

#[test]
fn a_problem_keeps_the_old_file() {
    let mut session = two_files();
    ask_for(&mut session, "a.rs");
    session.answer(Err(Problem::System("a.rs is already open".into())));
    assert_eq!(session.editor.message(), "a.rs is already open");
    assert_eq!((session.editor.name(), session.editor.prompt()), ("b.rs", None));
    assert_eq!(calls(&session).len(), 1);
}

#[test]
fn the_own_name_is_an_ordinary_save() {
    let mut session = two_files();
    ask_for(&mut session, "b.rs");
    session.answer(Ok(Answer::Done));
    assert_eq!((session.editor.name(), session.editor.is_modified()), ("b.rs", false));
    assert_eq!(session.editor.message(), "Saved /src/b.rs");
    session.press("y");
    ask_for(&mut session, "b.rs");
    session.answer(Err(Problem::ChangedOnDisk));
    session.press("C-x C-s");
    assert!(session.editor.prompt().unwrap().label.contains("Overwrite it?"));
}

#[test]
fn a_scratch_text_becomes_a_file() {
    let mut session = Session::new();
    session.press("h i C-x C-s");
    assert_eq!(session.calls.last().unwrap().call, Call::List { path: ".".into() });
    session.answer(Ok(listed("/home/work", Vec::new())));
    assert_eq!(input(&session), "/home/work/");
    session.write("a.txt");
    session.press("RET");
    let call = save_as(None, "/home/work/a.txt", "hi", false);
    assert_eq!(session.calls.last().unwrap().call, call);
    session.answer(Ok(opened("/home/work/a.txt", "hi")));
    assert_eq!((session.editor.name(), session.editor.is_modified()), ("a.txt", false));
    session.press("C-x b");
    assert_eq!(session.editor.message(), "No other file is open");
    session.press("C-z");
    assert_eq!(session.text(), "");
    assert!(matches!(session.calls.last().unwrap().call, Call::Edit { file: NEW, .. }));
}

#[test]
fn a_typed_path_is_not_changed_by_the_current_folder() {
    let mut session = Session::new();
    session.press("h C-x C-w a");
    let folder = session.last(|call| matches!(call, Call::List { .. }));
    session.reply(folder, Ok(listed("/home/work", Vec::new())));
    assert_eq!(input(&session), "a");
    session.press("RET");
    assert_eq!(session.calls.last().unwrap().call, save_as(None, "a", "h", false));
}

#[test]
fn a_scratch_text_that_was_closed_does_not_come_back() {
    let mut session = Session::new();
    session.press("h C-x C-w a RET");
    let save = session.last(|call| matches!(call, Call::SaveAs { .. }));
    session.press("C-g C-x k d");
    session.reply(save, Ok(opened("/a", "h")));
    assert_eq!(session.calls.last().unwrap().call, Call::Close { file: NEW });
    assert_eq!((session.editor.name(), session.text().as_str()), ("", ""));
}

#[test]
fn a_listing_has_no_other_name() {
    let mut session = listing();
    session.calls.clear();
    for keys in ["C-x C-w", "C-x C-s"] {
        session.press(keys);
        assert_eq!(session.editor.message(), "No file is open");
    }
    assert_eq!((session.calls.len(), session.editor.prompt()), (0, None));
}

#[test]
fn a_new_host_starts_before_a_file_is_saved_as() {
    let mut session = two_files();
    ask_for(&mut session, "c.rs");
    session.editor.disconnect("The host process exited", Duration::ZERO);
    assert_eq!(session.editor.prompt(), None);
    ask_for(&mut session, "c.rs");
    let message = "A new host is opening b.rs. Save it again";
    assert_eq!((session.editor.message(), session.editor.prompt()), (message, None));
    assert_eq!(session.effects, [Effect::StartHost]);

    // The `*scratch*` buffer is not a file on the host.
    let mut session = Session::new();
    session.write("one");
    session.editor.disconnect("The host process exited", Duration::ZERO);
    session.press("C-x C-w");
    session.write("/c.rs");
    session.press("RET");
    assert_eq!(session.effects, [Effect::StartHost]);
    let call = &session.calls.last().unwrap().call;
    assert!(matches!(call, Call::SaveAs { path, .. } if path.ends_with("/c.rs")), "{call:?}");
}
