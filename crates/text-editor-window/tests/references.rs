#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod session;

use session::Session;
use text_editor_protocol::{Answer, Call, FileId, Problem, Reference, Spot};
use text_editor_window::Slot;

const TEXT: &str = "fn one() {}\none();\nlet a = one();";

fn reference(path: &str, position: usize, line: usize, text: &str) -> Reference {
    Reference { spot: Spot { path: path.into(), position }, line, text: text.into() }
}

/// The references of `one`, in an order that a server can have.
fn references() -> Answer {
    Answer::References(vec![
        reference("/work/src/b/c.rs", 4, 1, "one() + 1;"),
        reference("/work/a.rs", 27, 2, "let a = one();"),
        reference("/work/a.rs", 3, 0, "fn one() {}"),
        reference("/work/a.rs", 12, 1, "one();"),
    ])
}

/// A session with the cursor on the call in the second line, and with the list of references.
fn with_references() -> Session {
    let mut session = Session::with("");
    session.open(FileId(1), "/work/a.rs", TEXT);
    session.press("down right M-?");
    let call = Call::References { file: FileId(1), position: 13 };
    assert_eq!(session.calls.last().unwrap().call, call);
    session.answer(Ok(references()));
    session
}

fn head(session: &Session) -> usize {
    session.editor.document().selections().primary().head
}

/// The rows of the list, and the selected one.
fn list(session: &mut Session) -> (Vec<String>, usize) {
    let pane = session.editor.screen(30, 80).documentation.unwrap();
    let rows = pane.rows.iter().zip(&pane.details);
    (rows.map(|(row, text)| format!("{} {text}", row.text())).collect(), pane.chosen.unwrap())
}

#[test]
fn the_current_file_comes_first_and_the_next_reference_is_selected() {
    let mut session = with_references();
    let rows =
        ["a.rs:1 fn one() {}", "a.rs:2 one();", "a.rs:3 let a = one();", "src/b/c.rs:2 one() + 1;"];
    assert_eq!(list(&mut session), (rows.map(str::to_owned).to_vec(), 2));
    session.press("RET");
    assert_eq!(head(&session), 27);
    session.press("M-,");
    assert_eq!(head(&session), 13);
}

#[test]
fn the_list_is_as_high_as_its_entries_and_keeps_its_height() {
    let mut session = with_references();
    let height = |session: &mut Session| {
        let layout = session.editor.screen(30, 80).layout;
        layout.find(Slot::Tool).map(|own| own.rows)
    };
    assert_eq!(height(&mut session), Some(4));
    session.write("c.rs");
    assert_eq!((list(&mut session).0.len(), height(&mut session)), (1, Some(4)));
    session.press("C-g");
    assert_eq!(height(&mut session), None);
    // A list that covers another pane has the usual height.
    session.press("C-h .");
    session.answer(Ok(Answer::Description { title: "fn one()".into(), text: Vec::new() }));
    assert_eq!(height(&mut session), Some(1));
    session.press("C-x b TAB");
    assert!(height(&mut session) > Some(4));
}

#[test]
fn a_reference_in_another_file_opens_it() {
    let mut session = with_references();
    session.write("c.rs one");
    assert_eq!(list(&mut session), (vec!["src/b/c.rs:2 one() + 1;".to_owned()], 0));
    session.press("RET");
    let path = "/work/src/b/c.rs".to_owned();
    assert_eq!(session.calls.last().unwrap().call, Call::Open { path: path.clone() });
    let text = "//\n one() + 1;".into();
    session.answer(Ok(Answer::Opened { file: FileId(2), path, text }));
    assert_eq!((session.editor.name(), head(&session)), ("c.rs", 4));
    session.press("M-,");
    assert_eq!((session.editor.name(), head(&session)), ("a.rs", 13));
}

#[test]
fn a_name_without_other_references_gets_a_plain_message() {
    let mut session = Session::with("one();");
    session.press("M-?");
    session.answer(Ok(Answer::References(vec![reference("/a.rs", 0, 0, "one();")])));
    assert_eq!(session.editor.message(), "No other references");
    session.press("M-?");
    session.answer(Ok(Answer::References(Vec::new())));
    assert_eq!(session.editor.message(), "No references found");
    session.press("M-?");
    session.answer(Err(Problem::NoServer));
    assert_eq!(session.editor.message(), "No language server is ready for this file");
    session.press("M-?");
    let call = session.last(|call| matches!(call, Call::References { .. }));
    session.press("right");
    session.reply(call, Ok(references()));
    assert!(session.editor.prompt().is_none());
}

#[test]
fn a_long_list_scrolls_to_the_selected_reference() {
    let mut session = Session::with(&"one\n".repeat(50));
    session.press("M-> up M-?");
    let found = (0..50).map(|line| reference("/a.rs", line * 4, line, "one"));
    session.answer(Ok(Answer::References(found.collect())));
    session.press("C-p");
    let (rows, chosen) = list(&mut session);
    assert_eq!(rows[chosen], "a.rs:50 one");
}
