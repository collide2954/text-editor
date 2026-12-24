#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod session;

use session::Session;
use text_editor_protocol::{Answer, Call, FileChange, FileId, Problem};
use text_editor_text::{Change, Edit};

const A: FileId = FileId(0);
const B: FileId = FileId(1);

fn change(path: &str, starts: &[usize]) -> FileChange {
    let edits = starts.iter().map(|&start| Edit::new(start..start + 3, "two")).collect();
    FileChange { path: path.into(), change: Change::new(edits).unwrap() }
}

/// Asks for the name `two` in place of `one`, and returns the number of the call.
fn rename(session: &mut Session) -> u64 {
    session.press("C-c r");
    assert_eq!(session.editor.prompt().unwrap().label, "Rename one to: ");
    assert_eq!(session.editor.prompt().unwrap().input, "one");
    session.press("DEL DEL DEL t w o RET");
    session.last(|call| matches!(call, Call::Rename { .. }))
}

fn opened(path: &str, text: &str) -> Answer {
    Answer::Opened { file: B, path: path.into(), text: text.into() }
}

#[test]
fn a_new_name_reaches_each_file_and_nothing_is_saved() {
    let mut session = Session::with("one one");
    let call = rename(&mut session);
    let name = Call::Rename { file: A, position: 0, name: "two".into() };
    assert_eq!(session.calls.last().unwrap().call, name);
    session.reply(call, Ok(Answer::Changes(vec![change("/a.rs", &[0, 4]), change("/b.rs", &[1])])));
    assert_eq!(session.calls.last().unwrap().call, Call::Open { path: "/b.rs".into() });
    assert_eq!(session.editor.message(), "");
    session.answer(Ok(opened("/b.rs", "(one)")));
    assert_eq!(session.editor.message(), "Renamed in 2 files");
    assert_eq!((session.editor.name(), session.text().as_str()), ("a.rs", "two two"));
    assert!(session.editor.is_modified());
    session.press("C-x b RET");
    assert_eq!((session.editor.name(), session.text().as_str()), ("b.rs", "(two)"));
    assert!(session.editor.is_modified());
    session.press("C-z");
    assert_eq!(session.text(), "(one)");
    session.press("C-x b RET");
    assert_eq!(session.text(), "two two");
}

#[test]
fn files_with_other_changes_are_counted() {
    let mut session = Session::with("one");
    session.open(B, "/b.rs", "one");
    session.press("end x C-x b RET");
    let call = rename(&mut session);
    session.reply(call, Ok(Answer::Changes(vec![change("/a.rs", &[0]), change("/b.rs", &[0])])));
    assert_eq!(session.editor.message(), "Renamed in 2 files, 1 of them not saved before");
}

#[test]
fn typing_before_the_answer_moves_the_new_name_or_keeps_it_out() {
    let mut session = Session::with("one\none");
    let call = rename(&mut session);
    session.press("M-< RET");
    session.reply(call, Ok(Answer::Changes(vec![change("/a.rs", &[4])])));
    assert_eq!(session.text(), "\none\ntwo");

    let mut session = Session::with("one\none");
    session.press("M->");
    let call = rename(&mut session);
    session.press("x");
    session.reply(call, Ok(Answer::Changes(vec![change("/a.rs", &[4])])));
    assert_eq!(session.text(), "one\nonex");
    assert_eq!(session.editor.message(), "Nothing was renamed. The text did not fit in a.rs");
}

#[test]
fn a_file_that_is_not_as_expected_stays_as_it_is() {
    let mut session = Session::with("one");
    let call = rename(&mut session);
    session.reply(call, Ok(Answer::Changes(vec![change("/a.rs", &[0]), change("/b.rs", &[1])])));
    session.answer(Ok(opened("/b.rs", "other")));
    assert_eq!(session.editor.message(), "Renamed in 1 file. The text did not fit in b.rs");
    let call = rename_two(&mut session);
    session.reply(call, Ok(Answer::Changes(vec![change("/c.rs", &[1])])));
    session.answer(Err(Problem::NotText));
    assert_eq!(session.editor.message(), "Nothing was renamed. The text did not fit in c.rs");
}

fn rename_two(session: &mut Session) -> u64 {
    session.press("C-c r x RET");
    session.last(|call| matches!(call, Call::Rename { .. }))
}

#[test]
fn the_same_name_or_no_name_asks_nothing() {
    let mut session = Session::with("one (");
    session.press("C-c r RET");
    session.press("C-c r DEL DEL DEL RET");
    session.press("end C-c r");
    assert_eq!(session.calls, []);
    assert_eq!(session.editor.message(), "The cursor is not on a name");
}

#[test]
fn a_rename_that_fails_says_why() {
    let mut session = Session::with("one");
    let call = rename(&mut session);
    session.reply(call, Err(Problem::System("two is a keyword".into())));
    assert_eq!((session.editor.message(), session.text().as_str()), ("two is a keyword", "one"));
}
