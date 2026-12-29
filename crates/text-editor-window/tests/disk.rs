//! Open files that another program changes, and edits that the host refuses.
#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod session;

use session::Session;
use text_editor_protocol::{Answer, Call, Event, FileId, Problem};
use text_editor_text::Text;
use text_editor_window::Effect;

const A: FileId = FileId(0);
const B: FileId = FileId(1);
const RELOAD: Call = Call::Reload { file: A };
const WARNING: &str = "a.rs changed on disk. Saving asks before it overwrites the file";

fn with(text: &str) -> Session {
    let mut session = Session::with(text);
    session.editor.set_formats(false);
    session
}

fn change(session: &mut Session, file: FileId) {
    let effects = session.editor.hear(Event::DiskChanged { file, is_gone: false });
    session.take(effects);
}

fn text(text: &str) -> Answer {
    Answer::Text(text.into())
}

fn calls(session: &mut Session) -> Vec<Call> {
    std::mem::take(&mut session.calls).into_iter().map(|request| request.call).collect()
}

fn cursor(session: &Session) -> usize {
    session.editor.document().selections().primary().head
}

/// Applies the edits of a file to a copy of the text that the host had.
fn on_host(session: &Session, file: FileId, old: &str) -> String {
    let mut copy = Text::from(old);
    for request in &session.calls {
        if let Call::Edit { file: own, change } = &request.call
            && *own == file
        {
            change.apply(&mut copy).unwrap();
        }
    }
    copy.to_string()
}

#[test]
fn a_file_without_changes_follows_the_disk() {
    let mut session = with("one\ntwo\nthree\n");
    session.press("down down C-f C-f");
    change(&mut session, A);
    assert_eq!(session.calls.last().unwrap().call, RELOAD);
    let new = "zero\none\n2\nthree\n";
    session.answer(Ok(text(new)));
    assert_eq!(session.text(), new);
    assert_eq!(on_host(&session, A, "one\ntwo\nthree\n"), new);
    assert_eq!(cursor(&session), new.find("ree").unwrap());
    assert_eq!(session.editor.message(), "Reloaded a.rs");
    assert!(!session.editor.is_modified());
    session.press("C-z");
    assert_eq!(session.text(), "one\ntwo\nthree\n");
    assert!(session.editor.is_modified());
}

#[test]
fn an_undo_to_the_saved_text_loads_the_newer_version() {
    let mut session = with("one\n");
    session.press("x");
    change(&mut session, A);
    assert_eq!(session.editor.message(), WARNING);
    session.calls.clear();
    session.press("C-z");
    assert!(!session.editor.is_modified());
    assert_eq!(session.calls.last().unwrap().call, RELOAD);
    session.answer(Ok(text("two\n")));
    assert_eq!((session.text(), session.editor.is_modified()), ("two\n".into(), false));
    // The loaded version is its own undo step, and the only saved one.
    session.press("C-z");
    assert_eq!((session.text(), session.editor.is_modified()), ("one\n".into(), true));
    session.press("C-S-z");
    assert_eq!((session.text(), session.editor.is_modified()), ("two\n".into(), false));
}

#[test]
fn a_cursor_at_the_start_of_a_line_stays_with_its_line() {
    let mut session = with("one\ntwo\n");
    session.press("down");
    change(&mut session, A);
    session.answer(Ok(text("one\nnew\nlines\ntwo\n")));
    session.press("x");
    assert_eq!(session.text(), "one\nnew\nlines\nxtwo\n");
}

#[test]
fn a_reload_above_the_view_does_not_move_the_view() {
    let lines =
        |from: usize| (from..100).map(|line| line.to_string()).collect::<Vec<_>>().join("\n");
    let mut session = with(&lines(10));
    session.editor.screen(10, 40);
    session.editor.scroll(30);
    let top = |session: &mut Session| session.editor.screen(10, 40).rows[0].parts[0].text.clone();
    let old = top(&mut session);
    change(&mut session, A);
    session.answer(Ok(text(&lines(0))));
    assert_eq!(top(&mut session), old);
}

#[test]
fn a_file_with_changes_keeps_them_and_asks_at_the_save() {
    let mut session = with("one");
    session.press("x");
    calls(&mut session);
    change(&mut session, A);
    assert_eq!((calls(&mut session), session.editor.message()), (Vec::new(), WARNING));
    session.press("C-x C-s");
    let label = &session.editor.prompt().unwrap().label;
    assert_eq!(label, "a.rs changed on disk. Overwrite it? (y/n) ");
    session.press("y");
    assert_eq!(calls(&mut session), [Call::Save { file: A, overwrite: true }]);
}

#[test]
fn typing_during_the_reload_keeps_the_file() {
    let mut session = with("one");
    change(&mut session, A);
    session.press("x");
    let reload = session.last(|call| *call == RELOAD);
    session.reply(reload, Ok(text("two")));
    assert_eq!((session.text().as_str(), session.editor.message()), ("xone", WARNING));
    session.press("C-x C-s");
    assert!(session.editor.prompt().is_some());
}

#[test]
fn a_hidden_file_follows_the_disk_too() {
    let mut session = with("one");
    session.open(B, "/src/b.rs", "three");
    change(&mut session, A);
    session.answer(Ok(text("two")));
    assert_eq!((session.text().as_str(), session.editor.message()), ("three", "Reloaded a.rs"));
    session.press("C-x b RET");
    assert_eq!(session.text(), "two");
    assert!(!session.editor.is_modified());
    change(&mut session, FileId(7));
    assert!(!session.calls.iter().any(|request| request.call == Call::Reload { file: FileId(7) }));
}

#[test]
fn only_the_last_of_several_changes_is_loaded() {
    let mut session = with("one");
    change(&mut session, A);
    let first = session.last(|call| *call == RELOAD);
    change(&mut session, A);
    let second = session.last(|call| *call == RELOAD);
    assert_ne!(first, second);
    session.reply(first, Ok(text("two")));
    assert_eq!(session.text(), "one");
    session.reply(second, Ok(text("three")));
    assert_eq!(session.text(), "three");
}

#[test]
fn a_deleted_file_keeps_its_text_and_comes_back_with_a_save() {
    let mut session = with("one");
    session.press("x");
    change(&mut session, A);
    session.editor.hear(Event::DiskChanged { file: A, is_gone: true });
    assert_eq!(session.editor.message(), "a.rs was deleted on disk");
    assert_eq!(session.text(), "xone");
    calls(&mut session);
    session.press("C-x C-s");
    assert_eq!(calls(&mut session), [Call::Save { file: A, overwrite: false }]);
}

fn delete(session: &mut Session) {
    let effects = session.editor.hear(Event::DiskChanged { file: A, is_gone: true });
    session.take(effects);
}

fn bottom(session: &mut Session) -> String {
    session.editor.screen(20, 80).bottom
}

/// The buffer has the only copy of the text.
#[test]
fn a_deleted_file_is_not_closed_without_a_question() {
    let mut session = with("one");
    delete(&mut session);
    session.press("C-x C-c");
    assert_eq!(bottom(&mut session), "a.rs was deleted on disk. Quit anyway? (y/n) ");
    session.press("n C-x k");
    let question = "a.rs was deleted on disk. Save it (s), close it (d) or cancel (n)? ";
    assert_eq!(bottom(&mut session), question);
    session.press("n");
    calls(&mut session);
    session.press("C-x s");
    assert_eq!(session.editor.message(), "a.rs was deleted on disk");
    assert_eq!(calls(&mut session), [], "only a save of the file itself creates it again");
    assert_eq!(session.editor.screen(20, 80).mode.to_string().get(..5), Some("U:**-"));
    session.press("x C-x s");
    assert_eq!(session.editor.message(), "a.rs was deleted on disk");
    assert!(!calls(&mut session).iter().any(|call| matches!(call, Call::Save { .. })));
    session.press("C-x k s");
    assert_eq!(calls(&mut session), [Call::Save { file: A, overwrite: false }]);
}

#[test]
fn a_file_that_is_back_is_closed_without_a_question() {
    let mut session = with("one");
    delete(&mut session);
    session.press("C-x C-s");
    session.answer(Ok(Answer::Done));
    session.press("C-x C-c");
    assert_eq!(session.effects, [Effect::Quit]);

    let mut session = with("one");
    delete(&mut session);
    change(&mut session, A);
    assert_eq!(session.calls.last().unwrap().call, RELOAD);
    session.answer(Ok(text("two")));
    session.press("C-x C-c");
    assert_eq!(session.effects, [Effect::Quit]);
}

#[test]
fn a_save_without_changes_loads_a_newer_version() {
    let mut session = with("one");
    session.press("C-x C-s");
    session.answer(Err(Problem::ChangedOnDisk));
    assert_eq!(session.calls.last().unwrap().call, RELOAD);
    session.answer(Ok(text("two")));
    assert_eq!((session.text().as_str(), session.editor.is_modified()), ("two", false));
}

#[test]
fn a_change_during_a_save_is_loaded_after_it() {
    let mut session = with("one");
    session.press("x C-x C-s");
    let save = session.last(|call| matches!(call, Call::Save { .. }));
    change(&mut session, A);
    session.reply(save, Ok(Answer::Done));
    assert_eq!(session.calls.last().unwrap().call, RELOAD);
    session.answer(Ok(text("xone")));
    assert!(!session.editor.is_modified());
    session.press("y C-x C-s");
    assert_eq!(session.calls.last().unwrap().call, Call::Save { file: A, overwrite: false });
}

#[test]
fn a_file_that_cannot_be_loaded_is_not_overwritten_without_a_question() {
    let mut session = with("one");
    change(&mut session, A);
    session.answer(Err(Problem::NotText));
    assert_eq!(session.editor.message(), "Could not reload a.rs: The file is not UTF-8 text");
    session.press("C-x C-s");
    assert!(session.editor.prompt().unwrap().label.contains("Overwrite it?"));
}

#[test]
fn each_save_asks_until_the_file_is_overwritten() {
    let mut session = with("one");
    session.press("x C-x C-s");
    session.answer(Err(Problem::ChangedOnDisk));
    let question = "a.rs changed on disk. Overwrite it? (y/n) ";
    for refusal in ["n", "C-g", "C-x C-s n"] {
        session.press("C-x C-s");
        assert_eq!(bottom(&mut session), question);
        session.press(refusal);
        assert!(session.editor.prompt().is_none(), "{refusal}");
    }
    session.press("C-x C-s y");
    assert_eq!(session.calls.last().unwrap().call, Call::Save { file: A, overwrite: true });
    session.answer(Ok(Answer::Done));
    assert!(!session.editor.is_modified());
    session.press("y C-x C-s");
    assert_eq!(session.calls.last().unwrap().call, Call::Save { file: A, overwrite: false });
}

#[test]
fn an_overwrite_is_not_taken_back_by_a_late_reload() {
    let mut session = with("one");
    change(&mut session, A);
    session.answer(Err(Problem::NotText));
    session.press("C-x C-s");
    change(&mut session, A);
    let reload = session.last(|call| *call == RELOAD);
    session.press("y");
    session.reply(reload, Ok(text("theirs")));
    session.answer(Ok(Answer::Done));
    assert_eq!((session.text().as_str(), session.editor.is_modified()), ("one", false));
}

fn revert(session: &mut Session) {
    session.press("M-x");
    session.write("revert-file");
    session.press("RET");
}

#[test]
fn a_revert_discards_the_changes_after_a_yes() {
    let mut session = with("one");
    revert(&mut session);
    assert_eq!(session.calls.last().unwrap().call, RELOAD);
    session.answer(Ok(text("one")));
    assert_eq!(session.editor.message(), "Reloaded a.rs");
    session.press("x y");
    calls(&mut session);
    revert(&mut session);
    let label = &session.editor.prompt().unwrap().label;
    assert_eq!(label, "a.rs is not saved. Discard the changes? (y/n) ");
    session.press("n");
    assert_eq!((calls(&mut session), session.text().as_str()), (Vec::new(), "xyone"));
    revert(&mut session);
    session.press("y");
    session.answer(Ok(text("two")));
    assert_eq!((session.text().as_str(), session.editor.is_modified()), ("two", false));
    session.press("C-z");
    assert_eq!(session.text(), "xyone");
}

#[test]
fn a_revert_reads_the_file_again_after_typing_or_another_change() {
    let mut session = with("one");
    session.press("x");
    revert(&mut session);
    session.press("y z");
    let first = session.last(|call| *call == RELOAD);
    session.reply(first, Ok(text("two")));
    let second = session.last(|call| *call == RELOAD);
    assert_ne!(first, second);
    assert_eq!(session.text(), "xzone");
    session.answer(Ok(text("two")));
    assert_eq!((session.text().as_str(), session.editor.is_modified()), ("two", false));
}

#[test]
fn nothing_is_reverted_without_a_file() {
    let mut session = Session::new();
    session.press("x");
    revert(&mut session);
    assert_eq!((session.calls.len(), session.editor.message()), (0, "No file is open"));
}

#[test]
fn the_host_gets_the_whole_text_after_a_refused_edit() {
    let mut session = with("one");
    let refused = || Err(Problem::OutOfSync { file: A });
    session.press("a b C-x C-s c");
    let is_sync = |call: &Call| matches!(call, Call::Edit { .. } | Call::Save { .. });
    let sent = std::mem::take(&mut session.calls);
    for request in sent.into_iter().filter(|request| is_sync(&request.call)) {
        session.reply(request.id, refused());
    }
    let whole = Call::Replace { file: A, text: "abcone".into(), edits: 3 };
    assert_eq!(calls(&mut session), [whole, Call::Save { file: A, overwrite: false }]);
    session.press("d");
    let edit = session.last(|call| matches!(call, Call::Edit { .. }));
    session.reply(edit, refused());
    let whole = Call::Replace { file: A, text: "abcdone".into(), edits: 4 };
    assert_eq!(session.calls.last().unwrap().call, whole);
}
