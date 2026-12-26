//! Code from a file that runs in the terminal.
#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod session;

use session::Session;
use text_editor_protocol::{Answer, Call, Code, FileId, Problem, Project, TerminalId};

const FILE: FileId = FileId(0);
const TERMINAL: TerminalId = TerminalId(0);

fn code() -> Code {
    Code {
        text: "a".into(),
        line: 0,
        path: "/a.py".into(),
        plugin: "python".into(),
        interpreter: "python3".into(),
    }
}

fn last(session: &Session) -> &Call {
    &session.calls.last().unwrap().call
}

#[test]
fn code_runs_in_a_new_terminal_and_the_cursor_stays_in_the_file() {
    let mut session = Session::with("ab\ncd");
    session.press("C-RET");
    assert_eq!(*last(&session), Call::Code { file: FILE, start: 0, end: 0 });
    session.answer(Ok(Answer::Code(code())));
    assert!(matches!(last(&session), Call::StartTerminal { file: Some(FILE), .. }));
    session.answer(Ok(Answer::Terminal { terminal: TERMINAL }));
    assert_eq!(*last(&session), Call::RunCode { terminal: TERMINAL, code: code() });
    assert!(!session.editor.screen(20, 70).terminal.unwrap().is_active);
    session.press("x");
    assert_eq!(session.text(), "xab\ncd");
}

#[test]
fn the_selection_runs_in_the_open_terminal() {
    let mut session = Session::with("ab\ncd");
    session.press("C-x t");
    session.answer(Ok(Answer::Terminal { terminal: TERMINAL }));
    session.press("C-x o right S-down C-RET");
    assert_eq!(*last(&session), Call::Code { file: FILE, start: 1, end: 4 });
    session.answer(Ok(Answer::Code(code())));
    assert_eq!(*last(&session), Call::RunCode { terminal: TERMINAL, code: code() });
}

#[test]
fn code_that_cannot_run_opens_no_terminal() {
    let mut session = Session::with("if a:");
    for (problem, message) in [
        (Problem::PartOfCode, "The line starts a block. Select the whole block to run it"),
        (Problem::NoCode, "No code at the cursor"),
        (Problem::NoInterpreter, "No active plugin can run code from this file"),
    ] {
        session.press("C-RET");
        session.answer(Err(problem));
        assert_eq!(session.editor.message(), message);
        assert_eq!(session.editor.screen(20, 70).terminal, None);
    }
    let mut session = Session::new();
    session.press("C-RET");
    assert_eq!((session.calls.len(), session.editor.message()), (0, "No file is open"));
}

#[test]
fn code_waits_for_a_yes_to_the_interpreter_and_to_the_project() {
    let mut session = Session::with("a");
    session.press("C-RET");
    let (plugin, name, program) = ("python".to_owned(), "Python".into(), "python".to_owned());
    let programs = vec![program.clone()];
    let refused = Problem::NotAllowed { plugin: plugin.clone(), name, programs: programs.clone() };
    session.answer(Err(refused));
    let bottom = session.editor.screen(20, 100).bottom;
    assert_eq!(bottom, "Allow the Python plugin to run python? C-c y for yes, C-c n for no");
    session.calls.clear();
    session.press("C-c y");
    let calls = |session: &Session| -> Vec<_> {
        session.calls.iter().map(|request| request.call.clone()).collect()
    };
    let again = Call::Code { file: FILE, start: 0, end: 0 };
    let allow = Call::Allow { plugin, programs };
    assert_eq!(calls(&session), [allow, again.clone()]);
    let project = Project { folder: "/work".into(), has_subfolders: true };
    session.answer(Err(Problem::NotTrusted { project: project.clone(), program }));
    session.editor.screen(20, 100);
    session.calls.clear();
    session.press("C-c y");
    assert_eq!(calls(&session), [Call::Trust { project }, again]);
    session.answer(Ok(Answer::Code(code())));
    let screen = session.editor.screen(20, 100);
    assert!(screen.terminal.is_some());
    assert_eq!((screen.documentation, screen.leaving), (None, None), "the terminal is visible");
}
