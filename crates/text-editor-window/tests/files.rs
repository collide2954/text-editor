#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod session;

use std::time::Duration;

use session::Session;
use text_editor_protocol::{Answer, Call, Event, Fault, FileId, Kind, Problem, Span, Spot};
use text_editor_window::Effect;

const A: FileId = FileId(0);
const B: FileId = FileId(1);

fn two_files() -> Session {
    let mut session = Session::with("one\ntwo");
    session.editor.set_formats(false);
    session.open(B, "/src/b.rs", "three");
    session
}

fn opened(file: FileId, path: &str, text: &str) -> Answer {
    Answer::Opened { file, path: path.into(), text: text.into() }
}

/// The fields of the mode line do not move when the host tells the branch of the file.
#[test]
fn a_new_file_has_the_branch_of_the_folder_around_it() {
    let mut session = Session::new();
    let branch = |session: &mut Session| session.editor.screen(20, 80).mode.branch;
    session.open(A, "/work/a.rs", "");
    assert_eq!(branch(&mut session), None);
    session.editor.hear(Event::Branch { file: A, branch: Some("main".into()) });
    session.open(B, "/work/own/b.rs", "");
    assert_eq!(branch(&mut session).as_deref(), Some("main"));
    session.editor.hear(Event::Branch { file: B, branch: Some("topic".into()) });
    session.open(FileId(2), "/work/own/src/c.rs", "");
    assert_eq!(branch(&mut session).as_deref(), Some("topic"), "the nearest folder counts");
    session.open(FileId(3), "/workshop/d.rs", "");
    assert_eq!(branch(&mut session), None);
    // The host knows it better.
    session.editor.hear(Event::Branch { file: FileId(2), branch: None });
    session.press("C-x b c . r s RET");
    assert_eq!(session.editor.name(), "c.rs");
    assert_eq!(branch(&mut session), None);
}

#[test]
fn a_paste_that_no_file_can_have_is_refused() {
    let mut session = Session::with(&"\n".repeat(300));
    for _ in 0..299 {
        session.press("C-S-down");
    }
    session.calls.clear();
    for is_click in [false, true] {
        let text = "x".repeat(1 << 20);
        let editor = &mut session.editor;
        let effects = if is_click { editor.paste_at(None, &text) } else { editor.paste(&text) };
        session.take(effects);
        assert_eq!(session.editor.message(), "The text would be too large for a file");
        assert_eq!((session.text().len(), session.calls.len()), (300, 0));
    }
}

/// The keys after a request for a file are for that file, however long the host reads it.
#[test]
fn keys_wait_for_a_file_that_opens() {
    let mut session = Session::with("one");
    session.press("C-x C-f b RET");
    let open = session.last(|call| matches!(call, Call::Open { .. }));
    session.press("x y");
    let bottom = session.editor.screen(20, 60).bottom;
    assert_eq!(
        (session.text().as_str(), bottom.as_str()),
        ("one", "Opening the file. C-g cancels")
    );
    session.reply(open, Ok(opened(B, "/b.rs", "two")));
    assert_eq!((session.editor.name(), session.text().as_str()), ("b.rs", "xytwo"));
    session.press("C-x b RET");
    assert_eq!((session.editor.name(), session.text().as_str()), ("a.rs", "one"));
}

#[test]
fn a_cancel_keeps_the_file_that_is_visible() {
    let mut session = Session::with("one");
    session.press("C-x C-f b RET");
    let open = session.last(|call| matches!(call, Call::Open { .. }));
    session.press("x C-g y");
    assert_eq!(session.text(), "yone");
    session.reply(open, Ok(opened(B, "/b.rs", "two")));
    assert_eq!((session.editor.name(), session.text().as_str()), ("a.rs", "yone"));
    assert_eq!(session.calls.last().unwrap().call, Call::Close { file: B });
}

#[test]
fn keys_for_a_file_that_does_not_open_are_dropped() {
    let mut session = Session::with("one");
    session.press("C-x C-f b RET");
    let open = session.last(|call| matches!(call, Call::Open { .. }));
    session.press("x y");
    session.reply(open, Err(Problem::System("no".into())));
    assert_eq!((session.text().as_str(), session.editor.message()), ("one", "no"));
    session.press("z");
    assert_eq!(session.text(), "zone");

    // The host can end before it answers.
    session.press("C-x C-f b RET x y");
    session.editor.disconnect("The host has ended", Duration::ZERO);
    session.press("C-/");
    assert_eq!(session.text(), "one");
}

#[test]
fn each_file_keeps_its_text_its_cursor_and_its_undo() {
    let mut session = Session::with("one\ntwo");
    session.press("down x");
    session.open(B, "/src/b.rs", "three");
    session.press("y");
    assert_eq!((session.editor.name(), session.text().as_str()), ("b.rs", "ythree"));
    session.press("C-x b RET");
    assert_eq!((session.editor.name(), session.text().as_str()), ("a.rs", "one\nxtwo"));
    session.press("z");
    assert_eq!(session.text(), "one\nxztwo");
    session.press("C-z C-z");
    assert_eq!(session.text(), "one\ntwo");
}

#[test]
fn an_open_path_is_shown_and_not_opened_again() {
    let mut session = two_files();
    session.press("C-x C-f");
    session.write("/a.rs");
    session.press("RET");
    assert!(session.calls.iter().all(|request| matches!(request.call, Call::List { .. })));
    assert_eq!(session.editor.name(), "a.rs");
}

#[test]
fn another_way_to_write_an_open_path_shows_the_same_file() {
    let mut session = two_files();
    session.press("x");
    session.open(FileId(2), "/src/b.rs", "three");
    assert_eq!(session.text(), "xthree");
    assert_eq!(session.calls.last().unwrap().call, Call::Close { file: FileId(2) });
}

#[test]
fn a_part_of_a_name_or_a_path_finds_an_open_file() {
    let mut session = two_files();
    session.open(FileId(2), "/test/b.rs", "");
    session.press("C-x b");
    let choices = session.editor.offers();
    assert_eq!(choices, ["b.rs", "a.rs"].map(|name| (name.into(), String::new())));
    session.write("a.");
    assert_eq!(session.editor.offers(), [("a.rs".into(), String::new())]);
    session.press("RET");
    assert_eq!(session.editor.name(), "a.rs");
    session.press("C-x b s r c RET");
    assert_eq!(session.text(), "three");
    session.press("C-x b q RET");
    assert_eq!(session.editor.message(), "No open file matches q");
}

#[test]
fn a_single_file_has_no_other_one() {
    let mut session = Session::with("");
    session.press("C-x b");
    assert_eq!(session.editor.message(), "No other file is open");
}

#[test]
fn what_the_host_tells_goes_to_its_file() {
    let mut session = two_files();
    let fault = Fault { start: 0, end: 3, is_error: true, message: "bad".into() };
    session.editor.hear(Event::Faults { file: A, index: 0, edits: 0, faults: vec![fault] });
    let lines = vec![vec![Span { start: 0, end: 3, kind: Kind::Keyword }]];
    session.editor.hear(Event::Colors { file: A, edits: 0, first: 0, removed: 0, lines });
    assert_eq!(session.editor.screen(9, 40).mode.errors, 0);
    session.press("C-x b RET");
    let screen = session.editor.screen(9, 40);
    assert_eq!((screen.mode.errors, screen.bottom.as_str()), (1, "bad"));
    assert_eq!(screen.rows[0].parts[0].kind, Some(Kind::Keyword));
}

#[test]
fn a_save_belongs_to_its_file_when_another_one_shows() {
    let mut session = two_files();
    session.press("x C-x C-s");
    let save = session.last(|call| matches!(call, Call::Save { file: B, .. }));
    session.press("C-x b RET y");
    session.reply(save, Ok(Answer::Done));
    assert_eq!(session.editor.message(), "Saved /src/b.rs");
    assert!(session.editor.is_modified());
    session.press("C-x b RET");
    assert!(!session.editor.is_modified());
}

#[test]
fn an_overwrite_belongs_to_its_file_when_another_one_shows() {
    let mut session = two_files();
    session.press("x C-x C-s");
    session.answer(Err(Problem::ChangedOnDisk));
    session.press("C-x C-s");
    let open = session.request("/c.rs");
    let opened = Answer::Opened { file: FileId(2), path: "/c.rs".into(), text: String::new() };
    session.reply(open, Ok(opened));
    session.press("y");
    assert_eq!(session.calls.last().unwrap().call, Call::Save { file: B, overwrite: true });
}

#[test]
fn a_closed_file_gives_way_to_the_last_one() {
    let mut session = two_files();
    session.press("C-x k");
    assert_eq!(session.calls.last().unwrap().call, Call::Close { file: B });
    assert_eq!(session.editor.name(), "a.rs");
    session.press("C-x k");
    assert_eq!((session.editor.name(), session.text().as_str()), ("", ""));
    session.press("C-x k");
    assert_eq!(session.editor.message(), "No file is open");
}

#[test]
fn two_files_with_one_name_are_told_apart_by_their_paths() {
    let mut session = two_files();
    session.open(FileId(2), "/test/b.rs", "");
    session.press("C-x b a RET C-x b");
    let choices = session.editor.offers();
    let expected = [("b.rs", "/test/b.rs"), ("b.rs", "/src/b.rs")];
    assert_eq!(choices, expected.map(|(name, path)| (name.into(), path.into())));
}

#[test]
fn a_file_with_unsaved_changes_stays_or_drops_them() {
    let mut session = two_files();
    session.press("x C-x k");
    let label = &session.editor.prompt().unwrap().label;
    let question = "b.rs is not saved. Save it (s), discard the changes (d) or cancel (n)? ";
    assert_eq!(label, question);
    session.press("y x n");
    assert_eq!((session.text().as_str(), session.editor.prompt()), ("xthree", None));
    session.press("C-x k d");
    assert_eq!(session.editor.name(), "a.rs");
}

#[test]
fn a_file_closes_after_its_save() {
    let mut session = two_files();
    session.press("x C-x k s");
    let save = Call::Save { file: B, overwrite: false };
    assert_eq!(session.calls.last().unwrap().call, save);
    assert_eq!(session.editor.name(), "b.rs");
    session.answer(Ok(Answer::Done));
    assert_eq!(session.editor.name(), "a.rs");
    assert_eq!(session.editor.message(), "Saved /src/b.rs");
    assert_eq!(session.calls.last().unwrap().call, Call::Close { file: B });
}

#[test]
fn a_file_stays_after_a_save_that_fails_or_comes_too_late() {
    let mut session = two_files();
    session.press("x C-x k s y");
    let save = session.last(|call| matches!(call, Call::Save { .. }));
    session.reply(save, Ok(Answer::Done));
    assert_eq!(session.text(), "xythree");
    session.press("C-x k s");
    session.answer(Err(Problem::ChangedOnDisk));
    session.press("C-x C-s y");
    session.answer(Ok(Answer::Done));
    assert_eq!(session.text(), "xythree");
    session.press("x C-x C-s");
    session.answer(Err(Problem::ChangedOnDisk));
    session.press("C-x k s n C-x C-s");
    session.answer(Ok(Answer::Done));
    assert_eq!(session.editor.name(), "b.rs");
}

#[test]
fn quitting_counts_the_unsaved_files_that_do_not_show() {
    let mut session = two_files();
    session.press("x C-x b RET C-x C-c");
    let label = &session.editor.prompt().unwrap().label;
    assert_eq!(label, "b.rs is not saved. Quit anyway? (y/n) ");
    session.press("n x C-x C-c");
    let label = &session.editor.prompt().unwrap().label;
    assert_eq!(label, "2 files are not saved. Quit anyway? (y/n) ");
    assert_eq!(session.effects, []);
    session.press("y");
    assert_eq!(session.effects, [Effect::Quit]);
}

#[test]
fn all_changed_files_are_saved_with_one_message() {
    let mut session = two_files();
    session.open(FileId(2), "/c.rs", "");
    session.press("x C-x b RET y C-x s");
    let [b, c] = [B, FileId(2)].map(|file| Call::Save { file, overwrite: false });
    let save = |session: &Session, wanted: &Call| session.last(|call| call == wanted);
    let (b, c) = (save(&session, &b), save(&session, &c));
    session.reply(b, Ok(Answer::Done));
    session.reply(c, Ok(Answer::Done));
    assert_eq!(session.editor.message(), "Saved 2 files");
    session.calls.clear();
    session.press("C-x s");
    assert_eq!((session.calls.len(), session.editor.message()), (0, "Every file is saved"));
}

#[test]
fn a_file_that_could_not_be_saved_is_told_with_the_others() {
    let mut session = two_files();
    session.press("x C-x b RET y C-x s");
    let [a, b] =
        [A, B].map(|file| session.last(|call| *call == Call::Save { file, overwrite: false }));
    session.reply(a, Err(Problem::System("the disk is full".into())));
    session.reply(b, Ok(Answer::Done));
    assert_eq!(session.editor.message(), "Saved 1 of 2 files. the disk is full");
    session.press("C-x C-c");
    assert!(session.editor.prompt().unwrap().label.starts_with("a.rs is not saved"));
}

#[test]
fn an_answer_closes_the_file_of_the_question() {
    let mut session = two_files();
    session.press("x M-. C-x k");
    let define = session.last(|call| matches!(call, Call::Define { .. }));
    let spot = Spot { path: "/a.rs".into(), position: 0 };
    session.reply(define, Ok(Answer::Spots(vec![spot])));
    assert_eq!(session.editor.name(), "b.rs");
    session.press("d");
    assert_eq!(session.calls.last().unwrap().call, Call::Close { file: B });
    assert_eq!(session.editor.name(), "a.rs");
}

#[test]
fn an_opened_file_waits_for_the_end_of_a_question() {
    let mut session = two_files();
    session.press("x C-x k");
    let open = session.request("/c.rs");
    let opened = Answer::Opened { file: FileId(2), path: "/c.rs".into(), text: String::new() };
    session.reply(open, Ok(opened));
    assert_eq!(session.editor.name(), "b.rs");
    session.press("n");
    assert_eq!((session.editor.name(), session.editor.prompt()), ("c.rs", None));
}

#[test]
fn a_commit_belongs_to_the_file_of_its_question() {
    let mut session = two_files();
    session.press("C-x v c o k");
    let open = session.request("/c.rs");
    let opened = Answer::Opened { file: FileId(2), path: "/c.rs".into(), text: String::new() };
    session.reply(open, Ok(opened));
    session.press("RET");
    let commit = Call::Commit { file: B, message: "ok".into() };
    assert_eq!(session.calls.last().unwrap().call, commit);
}

#[test]
fn saving_all_asks_for_each_file_that_changed_on_disk() {
    let mut session = two_files();
    session.press("x C-x b RET y C-x s");
    let [a, b] =
        [A, B].map(|file| session.last(|call| *call == Call::Save { file, overwrite: false }));
    session.reply(a, Err(Problem::ChangedOnDisk));
    session.reply(b, Ok(Answer::Done));
    let message = "Saved 1 of 2 files. a.rs changed on disk. Save it again to overwrite it";
    assert_eq!(session.editor.message(), message);
    session.press("C-x s y");
    assert_eq!(session.calls.last().unwrap().call, Call::Save { file: A, overwrite: true });
    session.answer(Ok(Answer::Done));
    assert_eq!(session.editor.message(), "Saved /a.rs");
}

#[test]
fn a_staged_file_is_named_when_another_one_shows() {
    let mut session = two_files();
    session.press("C-x v a C-x b RET");
    session.answer(Ok(Answer::Done));
    assert_eq!(session.editor.message(), "Staged b.rs");
}

#[test]
fn a_text_without_a_file_has_a_label_and_can_be_closed() {
    let mut session = Session::new();
    session.editor.set_formats(false);
    session.press("x");
    session.open(A, "/a.rs", "");
    session.open(B, "/b.rs", "");
    session.press("C-x b");
    let choices = session.editor.offers();
    assert_eq!(choices[1], ("*scratch*".into(), String::new()));
    session.press("ESC C-x s");
    assert_eq!(session.editor.message(), "*scratch* is not saved");
    session.press("y C-x s");
    session.answer(Ok(Answer::Done));
    let message = "Saved 1 of 2 files. *scratch* is not saved";
    assert_eq!(session.editor.message(), message);

    session.press("C-x b s c r RET");
    assert_eq!(session.text(), "x");
    session.press("C-x k");
    let label = &session.editor.prompt().unwrap().label;
    assert_eq!(label, "*scratch* is not saved. Discard it (d) or cancel (n)? ");
    session.calls.clear();
    session.press("s d");
    assert_eq!((session.editor.name(), session.calls.len()), ("b.rs", 0));
    session.press("C-x C-c");
    assert_eq!(session.effects, [Effect::Quit]);
}

#[test]
fn the_only_text_without_a_file_closes_after_a_yes() {
    let mut session = Session::new();
    session.press("x C-x k d");
    assert_eq!((session.text().as_str(), session.editor.is_modified()), ("", false));
}

#[test]
fn tab_keeps_a_file_that_was_found_by_its_path() {
    let mut session = Session::with("one");
    session.open(B, "/a/mod.rs", "first");
    session.open(FileId(2), "/b/mod.rs", "second");
    session.press("C-x b a . r RET C-x b a / TAB");
    assert_eq!(session.editor.prompt().unwrap().input, "/a/mod.rs");
    session.press("RET");
    assert_eq!(session.text(), "first");

    let mut session = two_files();
    session.press("C-x b RET C-x b s r c TAB");
    assert_eq!(session.editor.prompt().unwrap().input, "b.rs");
}

#[test]
fn the_prompt_for_a_file_starts_in_the_folder_of_the_file() {
    let mut session = two_files();
    let typed = |session: &mut Session, keys: &str| {
        session.calls.clear();
        session.press("C-g C-x C-f");
        assert_eq!(session.editor.prompt().unwrap().input, "/src/");
        session.press(keys);
        let mut calls = session.calls.iter().map(|request| &request.call);
        calls.rfind(|call| !matches!(call, Call::List { .. })).cloned()
    };
    let open = |path: &str| Some(Call::Open { path: path.into() });
    assert_eq!(typed(&mut session, "c RET"), open("/src/c"));
    assert_eq!(typed(&mut session, "/ c RET"), open("/c"));
    assert_eq!(typed(&mut session, "~ / c RET"), open("~/c"));
    assert_eq!(typed(&mut session, "C-a C-k c RET"), open("/src/c"));
    assert_eq!(typed(&mut session, "C-a C-k RET"), None);
}

#[test]
fn a_new_file_says_so() {
    let mut session = two_files();
    let new = |file, folder: Option<&str>| Event::New { file, folder: folder.map(str::to_owned) };
    session.editor.hear(new(B, None));
    assert_eq!(session.editor.message(), "New file");
    session.press("C-g");
    session.editor.hear(new(B, Some("/src/new")));
    assert_eq!(session.editor.message(), "New file. A save creates the folder /src/new");
    session.press("C-g");
    session.editor.hear(new(FileId(0), None));
    assert_eq!(session.editor.message(), "");
}
