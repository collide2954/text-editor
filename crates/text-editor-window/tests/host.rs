//! The end of a host, and a new one that opens the files again.
#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

#[path = "session/mod.rs"]
mod session;

use std::time::Duration;

use session::Session;
use text_editor_protocol::{Answer, Call, Event, FileId, Problem, Reply};
use text_editor_window::Effect;

const B: FileId = FileId(1);
const LONG: Duration = Duration::from_mins(1);
const REASON: &str = "The host process exited";

fn two_files() -> Session {
    let mut session = Session::with("one");
    session.open(B, "/b.rs", "two");
    session.editor.set_formats(false);
    session.calls.clear();
    session
}

fn end(session: &mut Session, ran: Duration) {
    let effects = session.editor.disconnect(REASON, ran);
    session.effects.clear();
    session.calls.clear();
    session.take(effects);
}

/// Answers the request for a file from the new host.
fn answer(session: &mut Session, path: &str, new: FileId, text: &str) {
    let open = session.last(|call| matches!(call, Call::Open { path: own } if own == path));
    let (path, text) = (path.into(), text.into());
    session.reply(open, Ok(Answer::Opened { file: new, path, text }));
}

fn calls(session: &Session) -> Vec<Call> {
    session.calls.iter().map(|request| request.call.clone()).collect()
}

fn open(path: &str) -> Call {
    Call::Open { path: path.into() }
}

#[test]
fn a_new_host_opens_the_files_again() {
    let mut session = two_files();
    session.press("x y");
    end(&mut session, LONG);
    assert_eq!(session.editor.message(), "The host process exited, and a new one starts");
    assert_eq!(session.effects, [Effect::StartHost]);
    let calls = calls(&session);
    let Call::NumberFrom { first } = calls[0] else { panic!("{calls:?}") };
    assert!(first > B.0);
    assert_eq!(calls[calls.len() - 2..], [open("/b.rs"), open("/a.rs")]);

    // The user types on before the file is open there.
    session.press("z");
    let [a, b] = [FileId(first), FileId(first + 1)];
    let late = session.last(|call| matches!(call, Call::Edit { file: B, .. }));
    session.reply(late, Err(Problem::UnknownFile));
    assert_eq!(session.editor.message(), "");
    answer(&mut session, "/b.rs", b, "two");
    let Call::Edit { file, change } = &session.calls.last().unwrap().call else { panic!() };
    let mut text = text_editor_text::Text::from("two");
    change.apply(&mut text).unwrap();
    assert_eq!((*file, text.to_string()), (b, "xyztwo".to_owned()));
    answer(&mut session, "/a.rs", a, "one");
    session.press("C-x C-s");
    let save = Call::Save { file: b, overwrite: false };
    assert_eq!(session.calls.last().unwrap().call, save);
    session.answer(Ok(Answer::Done));
    assert_eq!(session.editor.message(), "Saved /b.rs");
    assert!(!session.editor.is_modified());
}

/// The host reads the file without the unsaved text, which both panes already show.
#[test]
fn the_cursor_of_another_pane_stays_with_a_new_host() {
    let mut session = Session::with("one two");
    session.press("C-x 2 C-x o C-e C-b C-b C-b C-x o x y");
    end(&mut session, LONG);
    let Call::NumberFrom { first } = calls(&session)[0] else { panic!() };
    answer(&mut session, "/a.rs", FileId(first), "one two");
    session.press("C-x o !");
    assert_eq!(session.text(), "xyone !two");
}

#[test]
fn a_host_that_ends_soon_starts_again_with_a_save() {
    let mut session = two_files();
    session.press("x");
    end(&mut session, Duration::ZERO);
    let message = "The host process exited. The next save starts a new one";
    assert_eq!((session.editor.message(), session.effects.len()), (message, 0));
    session.press("C-x C-s");
    assert_eq!(session.effects, [Effect::StartHost]);
    // It can end again, and the file is still not saved.
    end(&mut session, Duration::ZERO);
    let message = "The host process exited, so b.rs is not saved";
    assert_eq!((session.editor.message(), session.effects.len()), (message, 0));
    assert!(session.editor.is_modified());
    session.press("C-x C-s");
    answer(&mut session, "/b.rs", FileId(9), "two");
    assert_eq!(calls(&session).last(), Some(&Call::Save { file: FileId(9), overwrite: false }));
}

#[test]
fn a_file_that_opens_without_a_host_starts_one() {
    let mut session = two_files();
    end(&mut session, Duration::ZERO);
    session.press("C-x C-f c RET");
    assert_eq!(session.effects, [Effect::StartHost]);
    assert_eq!(calls(&session).last(), Some(&open("/c")));
}

#[test]
fn a_save_during_the_end_goes_to_the_new_host() {
    let mut session = two_files();
    session.press("x C-x C-s");
    end(&mut session, LONG);
    answer(&mut session, "/b.rs", FileId(9), "two");
    assert_eq!(calls(&session).last(), Some(&Call::Save { file: FileId(9), overwrite: false }));

    let mut session = two_files();
    session.press("x C-x C-s");
    end(&mut session, LONG);
    // The old host has already written the file.
    answer(&mut session, "/b.rs", FileId(9), "xtwo");
    assert!(!session.editor.is_modified());
}

#[test]
fn changes_on_the_disk_without_a_host_are_not_lost() {
    // Without changes in the buffer, it follows the disk.
    let mut session = two_files();
    end(&mut session, LONG);
    answer(&mut session, "/b.rs", FileId(9), "new two");
    assert_eq!((session.text().as_str(), session.editor.is_modified()), ("new two", false));

    let mut session = two_files();
    session.press("x");
    end(&mut session, LONG);
    answer(&mut session, "/b.rs", FileId(9), "new two");
    assert_eq!(session.text(), "xtwo");
    session.press("C-x C-s");
    let question = "b.rs changed on disk. Overwrite it? (y/n) ";
    assert_eq!(session.editor.prompt().unwrap().label, question);
}

#[test]
fn a_file_that_the_new_host_does_not_find_keeps_its_text() {
    let mut session = two_files();
    end(&mut session, LONG);
    answer(&mut session, "/b.rs", FileId(9), "");
    session.editor.hear(Event::New { file: FileId(9), folder: None });
    assert_eq!(session.text(), "two");
    assert_eq!(session.editor.message(), "b.rs was deleted on disk");
    session.press("C-x k");
    assert!(session.editor.prompt().is_some());
}

#[test]
fn a_file_that_does_not_open_again_is_tried_with_the_next_save() {
    let mut session = two_files();
    session.press("x");
    end(&mut session, LONG);
    let fail = |session: &mut Session| {
        let open = session.last(|call| *call == open("/b.rs"));
        session.reply(open, Err(Problem::System("No permission".into())));
    };
    fail(&mut session);
    assert_eq!(session.editor.message(), "The new host could not open b.rs: No permission");
    session.calls.clear();
    session.press("C-x C-s");
    assert_eq!(calls(&session), [open("/b.rs")]);
    fail(&mut session);
    let message = "b.rs is not saved, because the new host could not open it: No permission";
    assert_eq!(session.editor.message(), message);
    session.press("C-x C-s");
    answer(&mut session, "/b.rs", FileId(9), "two");
    assert_eq!(calls(&session).last(), Some(&Call::Save { file: FileId(9), overwrite: false }));
}

#[test]
fn all_files_are_saved_on_the_new_host() {
    let mut session = two_files();
    session.press("x C-x b RET y");
    end(&mut session, Duration::ZERO);
    session.press("C-x s");
    let ids = [("/a.rs", FileId(8), "one"), ("/b.rs", FileId(9), "two")];
    for (path, id, text) in ids {
        answer(&mut session, path, id, text);
        let save = session.last(|call| matches!(call, Call::Save { file, .. } if *file == id));
        let effects = session.editor.receive(Reply { id: save, result: Ok(Answer::Done) });
        session.take(effects);
    }
    assert_eq!(session.editor.message(), "Saved 2 files");
}
