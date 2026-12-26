#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod session;

use session::Session;
use text_editor_protocol::{Answer, Call, FileId, Problem, TerminalId};

const FILE: FileId = FileId(0);
const TERMINAL: TerminalId = TerminalId(0);

fn words() -> Vec<String> {
    ["go", "test"].map(str::to_owned).to_vec()
}

fn not_allowed() -> Result<Answer, Problem> {
    Err(Problem::NotAllowed { plugin: "go".into(), name: "Go".into(), programs: vec!["go".into()] })
}

/// The calls since the last look.
fn calls(session: &mut Session) -> Vec<Call> {
    std::mem::take(&mut session.calls).into_iter().map(|request| request.call).collect()
}

fn run() -> Call {
    Call::Run { terminal: TERMINAL, folder: "/".into(), words: words() }
}

#[test]
fn a_test_runs_in_a_new_terminal_and_the_cursor_stays_in_the_file() {
    let mut session = Session::with("text");
    session.press("C-f C-c t");
    let call = Call::Test { file: FILE, position: Some(1) };
    assert_eq!(session.calls.last().unwrap().call, call);
    session.answer(Ok(Answer::Command(words())));
    let start = session.calls.last().unwrap().call.clone();
    assert!(matches!(start, Call::StartTerminal { file: Some(FILE), .. }), "{start:?}");
    session.calls.drain(..session.calls.len() - 1);
    session.answer(Ok(Answer::Terminal { terminal: TERMINAL }));
    assert_eq!(calls(&mut session).last(), Some(&run()));
    let screen = session.editor.screen(20, 80);
    assert!(!screen.terminal.unwrap().is_active);
    session.press("x");
    assert_eq!(session.text(), "txext");
}

#[test]
fn all_tests_run_in_the_open_terminal() {
    let mut session = Session::with("text");
    session.press("C-x t");
    session.answer(Ok(Answer::Terminal { terminal: TERMINAL }));
    session.press("C-x o");
    calls(&mut session);
    session.press("C-c T");
    assert_eq!(session.calls.last().unwrap().call, Call::Test { file: FILE, position: None });
    session.answer(Ok(Answer::Command(words())));
    assert_eq!(calls(&mut session).last(), Some(&run()));
}

#[test]
fn a_changed_file_has_to_be_saved_before_its_tests() {
    let mut session = Session::with("text");
    session.press("x");
    calls(&mut session);
    session.press("C-c t C-c T");
    assert_eq!(calls(&mut session), []);
    assert_eq!(session.editor.message(), "Save a.rs first");
    let mut session = Session::new();
    session.press("C-c t");
    assert_eq!(session.editor.message(), "No file is open");
}

/// Saves an edited file without a formatter, up to the answer of the host.
fn saving() -> (Session, u64) {
    let mut session = Session::with("");
    session.write("x");
    session.press("C-x C-s");
    session.answer(Err(Problem::NoServer));
    let save = session.last(|call| matches!(call, Call::Save { .. }));
    calls(&mut session);
    (session, save)
}

#[test]
fn a_command_during_a_save_runs_after_it() {
    for (keys, call) in [
        ("C-x v a", Call::Stage { file: FILE }),
        ("C-c T", Call::Test { file: FILE, position: None }),
    ] {
        let (mut session, save) = saving();
        session.press(keys);
        assert_eq!(session.editor.message(), "Saving a.rs first");
        assert_eq!(calls(&mut session), []);
        session.reply(save, Ok(Answer::Done));
        assert_eq!(calls(&mut session), [call]);
        session.press("C-x C-s");
        session.answer(Err(Problem::NoServer));
        session.answer(Ok(Answer::Done));
        let again = |call: &Call| matches!(call, Call::Stage { .. } | Call::Test { .. });
        assert!(!calls(&mut session).iter().any(again), "it runs once");
    }
}

#[test]
fn a_command_during_a_save_needs_the_text_that_is_saved() {
    let (mut session, save) = saving();
    session.write("y");
    session.press("C-x v a");
    assert_eq!(session.editor.message(), "Save a.rs first");
    session.reply(save, Ok(Answer::Done));
    assert!(!calls(&mut session).iter().any(|call| matches!(call, Call::Stage { .. })));
}

#[test]
fn a_failed_save_cancels_the_command_that_waits() {
    let (mut session, save) = saving();
    session.press("C-x v a");
    session.reply(save, Err(Problem::System("The disk is full".into())));
    assert_eq!(calls(&mut session), []);
    assert_eq!(session.editor.message(), "The disk is full");
}

#[test]
fn a_test_does_not_run_for_another_file() {
    let (mut session, save) = saving();
    session.press("C-c T");
    session.open(FileId(1), "/b.rs", "");
    session.reply(save, Ok(Answer::Done));
    assert!(!calls(&mut session).iter().any(|call| matches!(call, Call::Test { .. })));
    let message = "The command for a.rs did not run, because you left the file";
    assert_eq!(session.editor.message(), message);
}

#[test]
fn a_yes_to_the_program_runs_the_test_that_waited() {
    let mut session = Session::with("text");
    session.press("C-c t");
    session.answer(not_allowed());
    let bottom = session.editor.screen(20, 100).bottom;
    assert_eq!(bottom, "Allow the Go plugin to run go? C-c y for yes, C-c n for no");
    calls(&mut session);
    session.press("C-c y");
    let allow = Call::Allow { plugin: "go".into(), programs: vec!["go".into()] };
    let again = Call::Test { file: FILE, position: Some(0) };
    assert_eq!(calls(&mut session), [allow, again]);
}

#[test]
fn a_no_runs_nothing_and_the_next_try_asks_again() {
    let mut session = Session::with("text");
    for _ in 0..2 {
        session.press("C-c T");
        session.answer(not_allowed());
        assert!(session.editor.screen(20, 100).bottom.contains("plugin to run go?"));
        calls(&mut session);
        session.press("C-c n");
        assert_eq!(calls(&mut session), []);
        assert_eq!(session.editor.message(), "The Go plugin is not allowed to run go");
    }
}

#[test]
fn a_problem_with_the_test_is_told() {
    let mut session = Session::with("text");
    session.press("C-c t");
    session.answer(Err(Problem::System("No test at the cursor".into())));
    assert_eq!(session.editor.message(), "No test at the cursor");
    assert!(session.editor.screen(20, 80).terminal.is_none());
}
