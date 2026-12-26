#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod session;

use session::Session;
use text_editor_protocol::{Answer, Call, FileId, Problem, Spot};
use text_editor_window::Command;

fn spots(path: &str, position: usize) -> Answer {
    let spot = |position| Spot { path: path.into(), position };
    Answer::Spots(vec![spot(position), spot(0)])
}

fn head(session: &Session) -> usize {
    session.editor.document().selections().primary().head
}

#[test]
fn a_definition_in_the_same_file_and_the_way_back() {
    let mut session = Session::with("fn one() {}\none();");
    session.press("down M-.");
    assert_eq!(session.calls[0].call, Call::Define { file: FileId(0), position: 12 });
    session.answer(Ok(spots("/a.rs", 3)));
    assert_eq!(head(&session), 3);
    session.press("home x M-,");
    assert_eq!(head(&session), 13);
    session.press("M-,");
    assert_eq!(session.editor.message(), "No earlier position to go back to");
}

#[test]
fn a_definition_in_another_file_opens_it() {
    let mut session = Session::with("one();");
    session.press("M-.");
    session.answer(Ok(spots("/b.rs", 3)));
    assert_eq!(session.calls.last().unwrap().call, Call::Open { path: "/b.rs".into() });
    let text = "fn one() {}".into();
    session.answer(Ok(Answer::Opened { file: FileId(1), path: "/b.rs".into(), text }));
    assert_eq!((session.editor.name(), head(&session)), ("b.rs", 3));
    session.press("M-,");
    assert_eq!((session.editor.name(), head(&session)), ("a.rs", 0));
}

/// `go-forward` undoes `go-back`, until another jump starts a new way.
#[test]
fn the_way_back_leads_forward_again() {
    let mut session = Session::with("fn one() {}\none();");
    let go = |session: &mut Session, command| {
        let effects = session.editor.run(command);
        session.take(effects);
        head(session)
    };
    session.press("down M-.");
    session.answer(Ok(spots("/a.rs", 3)));
    session.press("right");
    assert_eq!(go(&mut session, Command::GoBack), 12);
    session.press("home x");
    assert_eq!(go(&mut session, Command::GoForward), 4);
    assert_eq!(go(&mut session, Command::GoBack), 13);
    session.press("M-.");
    session.answer(Ok(spots("/a.rs", 3)));
    assert_eq!(go(&mut session, Command::GoForward), 3);
    assert_eq!(session.editor.message(), "No later position to go to");
}

#[test]
fn a_definition_in_a_changed_file_moves_with_its_text() {
    let mut session = Session::with("one();");
    session.open(FileId(1), "/b.rs", "fn one() {}");
    session.press("x C-x b RET M-.");
    session.answer(Ok(spots("/b.rs", 4)));
    assert_eq!((session.editor.name(), head(&session)), ("b.rs", 4));
}

#[test]
fn a_name_without_a_definition_gets_a_plain_message() {
    let mut session = Session::with("one();");
    session.press("M-.");
    session.answer(Ok(Answer::Spots(Vec::new())));
    assert_eq!(session.editor.message(), "No definition found");
    session.press("M-.");
    session.answer(Err(Problem::NoServer));
    assert_eq!(session.editor.message(), "No language server is ready for this file");
}

#[test]
fn a_late_definition_does_not_take_the_user_away() {
    let mut session = Session::with("one();");
    session.press("M-.");
    let define = session.calls.last().unwrap().id;
    session.press("x");
    session.reply(define, Ok(spots("/a.rs", 5)));
    assert_eq!(head(&session), 1);
}

#[test]
fn the_way_back_leaves_out_closed_files() {
    let mut session = Session::with("one();");
    session.open(FileId(1), "/b.rs", "one();");
    session.press("M-.");
    session.answer(Ok(spots("/a.rs", 3)));
    session.press("C-x b RET C-x k M-,");
    assert_eq!(session.editor.message(), "No earlier position to go back to");
}

#[test]
fn a_far_definition_shows_with_the_lines_around_it() {
    let mut session = Session::with(&"x\n".repeat(100));
    session.editor.screen(9, 40);
    session.press("M-.");
    session.answer(Ok(spots("/a.rs", 100)));
    let lines: Vec<_> = session.editor.screen(9, 40).rows.iter().map(|row| row.line).collect();
    assert_eq!(lines, (48..57).collect::<Vec<_>>());
}
