#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod session;

use session::Session;
use text_editor_protocol::{Answer, Call, Event, Fault, FileId, Problem, TerminalId};

const FILE: FileId = FileId(0);

fn description(text: &str) -> Answer {
    Answer::Description { title: "fn one() -> u8".into(), text: text.into() }
}

fn bottom(session: &mut Session) -> String {
    session.editor.screen(20, 40).bottom
}

/// Lets the cursor rest, and says whether that made a call.
fn rest(session: &mut Session) -> bool {
    session.calls.clear();
    let Some(here) = session.editor.resting() else { return false };
    let effects = session.editor.describe(here);
    session.take(effects);
    !session.calls.is_empty()
}

fn reading(text: &str) -> Session {
    let mut session = Session::with("one();");
    session.editor.set_size(20, 40);
    session.press("C-h .");
    session.answer(Ok(description(text)));
    session
}

fn lines(session: &mut Session) -> Vec<String> {
    session.editor.screen(20, 40).documentation.unwrap().lines
}

#[test]
fn a_cursor_that_rests_on_a_name_shows_its_type_until_it_moves() {
    let mut session = Session::with("one();");
    assert!(rest(&mut session));
    assert_eq!(session.calls[0].call, Call::Describe { file: FILE, position: 0 });
    session.answer(Ok(description("")));
    assert_eq!(bottom(&mut session), "fn one() -> u8");
    session.press("right");
    assert_eq!(bottom(&mut session), "");
}

#[test]
fn a_cursor_that_moved_in_the_meantime_does_not_rest() {
    let mut session = Session::with("one();");
    let here = session.editor.resting().unwrap();
    session.press("right");
    assert_eq!(session.editor.describe(here), []);
    assert_ne!(session.editor.resting(), Some(here));
    assert!(rest(&mut session));
    let call = session.calls[0].id;
    session.press("right");
    session.reply(call, Ok(description("")));
    assert_eq!(bottom(&mut session), "");
}

#[test]
fn only_a_name_is_described_and_only_when_the_line_is_free() {
    let mut session = Session::with("one ( 12");
    session.press("end");
    assert!(!rest(&mut session));
    session.press("left left left");
    assert!(!rest(&mut session));
    session.press("home M-x");
    assert!(!rest(&mut session));
    session.press("ESC C-x");
    assert!(!rest(&mut session));
    session.press("q");
    assert!(!rest(&mut session));
    session.press("right");
    assert!(rest(&mut session));
    let fault = Fault { start: 0, end: 1, is_error: true, message: "bad".into() };
    session.editor.hear(Event::Faults { file: FILE, server: 0, edits: 0, faults: vec![fault] });
    assert!(!rest(&mut session));
}

#[test]
fn a_name_without_a_type_stays_quiet() {
    let mut session = Session::with("one();");
    rest(&mut session);
    session.answer(Err(Problem::NoServer));
    assert_eq!(bottom(&mut session), "");
}

#[test]
fn the_documentation_opens_below_the_file_and_q_closes_it() {
    let mut session = reading("Gives one.\n\n    let a = one();");
    let screen = session.editor.screen(20, 40);
    let pane = screen.documentation.unwrap();
    assert_eq!(pane.lines, ["fn one() -> u8", "", "Gives one.", "", "    let a = one();"]);
    assert!(pane.mode.is_active && pane.height == 8);
    session.press("x");
    assert_eq!(session.text(), "one();");
    assert!(session.editor.message().starts_with("Press q to close"));
    session.press("q x");
    assert_eq!(session.editor.screen(20, 40).documentation, None);
    assert_eq!(session.text(), "xone();");
}

#[test]
fn the_documentation_scrolls_and_breaks_long_lines() {
    let mut session = reading(&"many words ".repeat(40));
    assert_eq!(lines(&mut session)[2], "many words many words many words many");
    let first = lines(&mut session);
    session.press("down");
    assert_eq!(lines(&mut session)[..7], first[1..]);
    session.press("M->");
    let last = lines(&mut session);
    session.press("next C-n");
    assert_eq!(lines(&mut session), last);
    session.editor.scroll_pane(-99);
    assert_eq!(lines(&mut session), first);
}

#[test]
fn the_user_can_go_between_the_file_and_the_documentation() {
    let mut session = reading("Gives one.");
    session.press("C-x o q");
    assert_eq!(session.text(), "qone();");
    session.press("C-x o q");
    assert_eq!(session.text(), "qone();");
    assert_eq!(session.editor.screen(20, 40).documentation, None);
}

#[test]
fn a_command_that_changes_the_text_waits_for_the_file() {
    let mut session = reading("Gives one.");
    session.press("M-x c u t RET C-y");
    let effects = session.editor.paste("text");
    session.take(effects);
    assert_eq!((session.text().as_str(), session.effects.len()), ("one();", 0));
}

#[test]
fn the_pane_shows_the_terminal_or_the_documentation() {
    let mut session = Session::with("one();");
    session.editor.set_size(20, 40);
    session.press("C-x t");
    session.answer(Ok(Answer::Terminal { terminal: TerminalId(0) }));
    session.press("C-x o C-h .");
    session.answer(Ok(description("Gives one.")));
    let screen = session.editor.screen(20, 40);
    assert!(screen.terminal.is_none() && screen.documentation.is_some());
    session.press("q");
    let screen = session.editor.screen(20, 40);
    assert!(!screen.terminal.unwrap().is_active && screen.documentation.is_none());
    session.press("C-h .");
    session.answer(Ok(description("Gives one.")));
    session.press("C-x t l");
    assert!(matches!(session.calls.last().unwrap().call, Call::Type { .. }));
    assert!(session.editor.screen(20, 40).terminal.unwrap().is_active);
}

#[test]
fn a_name_without_documentation_gets_a_plain_message() {
    let mut session = Session::with("one();");
    session.press("C-h .");
    session.answer(Ok(Answer::Description { title: String::new(), text: String::new() }));
    assert_eq!(session.editor.message(), "Nothing is known about this name");
    session.press("C-h .");
    session.answer(Err(Problem::NoServer));
    assert_eq!(session.editor.message(), "No language server is ready for this file");
}

#[test]
fn a_click_on_a_name_after_a_message_lets_the_cursor_rest() {
    let mut session = Session::with("one();");
    session.editor.screen(20, 40);
    session.press("C-x q");
    assert!(!rest(&mut session));
    session.editor.click(0, 1, false);
    assert!(rest(&mut session));
}
