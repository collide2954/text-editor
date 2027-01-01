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
}

/// The texts of the two files. The current one stays the same.
fn texts(session: &mut Session) -> [String; 2] {
    let text = session.text();
    session.press("C-x b RET");
    let other = session.text();
    session.press("C-x b RET");
    [text, other]
}

/// A name that was changed in both files, with `a.rs` in the pane.
fn renamed() -> Session {
    let mut session = Session::with("one one");
    session.open(B, "/b.rs", "(one)");
    session.press("C-x b RET");
    let call = rename(&mut session);
    session.reply(call, Ok(Answer::Changes(vec![change("/a.rs", &[0, 4]), change("/b.rs", &[1])])));
    assert_eq!(texts(&mut session), ["two two", "(two)"]);
    session.calls.clear();
    session
}

#[test]
fn an_undo_of_a_rename_changes_each_file() {
    let mut session = renamed();
    session.press("C-z");
    assert_eq!(session.editor.message(), "Undone in 2 files");
    let edited = |session: &Session| {
        let file =
            |call: &Call| if let Call::Edit { file, .. } = call { Some(*file) } else { None };
        session.calls.iter().filter_map(|request| file(&request.call)).collect::<Vec<_>>()
    };
    assert_eq!(edited(&session), [A, B]);
    assert_eq!(texts(&mut session), ["one one", "(one)"]);
    session.press("C-S-z");
    assert_eq!(session.editor.message(), "Redone in 2 files");
    assert_eq!(texts(&mut session), ["two two", "(two)"]);
    session.press("C-x b RET C-z");
    assert_eq!(texts(&mut session), ["(one)", "one one"]);
}

#[test]
fn a_file_with_later_changes_keeps_the_new_name() {
    let mut session = renamed();
    session.press("C-x b RET end x C-x b RET C-z");
    assert_eq!(session.editor.message(), "Undone in 1 file, but not in b.rs");
    assert_eq!(texts(&mut session), ["one one", "(two)x"]);
    // The later change is undone first, and then the rename. The other file already has the old name.
    session.press("C-x b RET C-z");
    assert_eq!((session.editor.message(), session.text().as_str()), ("", "(two)"));
    session.press("C-z");
    assert_eq!(session.editor.message(), "");
    assert_eq!(texts(&mut session), ["(one)", "one one"]);
}

#[test]
fn a_closed_file_keeps_the_new_name() {
    let mut session = renamed();
    session.press("C-x b RET C-x k d C-z");
    assert_eq!((session.editor.name(), session.text().as_str()), ("a.rs", "one one"));
    assert_eq!(session.editor.message(), "Undone in 1 file, but not in b.rs");
}

/// The message about a change of many files has the number of the closed ones in place of their names.
#[test]
fn a_rename_in_many_files_is_undone_in_all_of_them() {
    for (count, closed, but) in [
        (5, 2, ", but not in b2.rs and b3.rs"),
        (5, 4, ", but not in 4 other files"),
        (101, 0, ""),
        (101, 1, ", but not in 1 other file"),
        (101, 2, ", but not in 2 other files"),
    ] {
        let mut session = Session::with("one one");
        let mut changes = vec![change("/a.rs", &[0])];
        for number in 2..=count {
            session.open(FileId(number), &format!("/b{number}.rs"), "one");
            changes.push(change(&format!("/b{number}.rs"), &[0]));
        }
        session.open(A, "/a.rs", "one one");
        let call = rename(&mut session);
        session.reply(call, Ok(Answer::Changes(changes)));
        for number in 2..2 + closed {
            session.press("C-x b");
            session.write(&format!("b{number}.rs"));
            session.press("RET C-x k d");
        }
        if session.editor.name() != "a.rs" {
            session.press("C-x b");
            session.write("a.rs");
            session.press("RET");
        }
        session.press("C-/");
        assert_eq!(session.editor.name(), "a.rs");
        let undone = count - closed;
        let files = if undone == 1 { "1 file".into() } else { format!("{undone} files") };
        assert_eq!(session.editor.message(), format!("Undone in {files}{but}"));
    }
}

#[test]
fn files_with_other_changes_are_counted() {
    let mut session = Session::with("one");
    session.open(B, "/b.rs", "one");
    session.press("end x C-x b RET");
    let call = rename(&mut session);
    session.reply(call, Ok(Answer::Changes(vec![change("/a.rs", &[0]), change("/b.rs", &[0])])));
    assert_eq!(session.editor.message(), "Renamed in 2 files, 1 with earlier unsaved changes");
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
    assert_eq!(session.editor.message(), "Nothing was renamed. Could not change a.rs");
}

#[test]
fn a_file_that_is_not_as_expected_stays_as_it_is() {
    let mut session = Session::with("one");
    let call = rename(&mut session);
    session.reply(call, Ok(Answer::Changes(vec![change("/a.rs", &[0]), change("/b.rs", &[1])])));
    session.answer(Ok(opened("/b.rs", "other")));
    assert_eq!(session.editor.message(), "Renamed in 1 file. Could not change b.rs");
    let call = rename_two(&mut session);
    session.reply(call, Ok(Answer::Changes(vec![change("/c.rs", &[1])])));
    session.answer(Err(Problem::NotText));
    assert_eq!(session.editor.message(), "Nothing was renamed. Could not change c.rs");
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
