#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod session;

use std::time::Duration;

use session::Session;
use text_editor_protocol::{Answer, Call, FileId, Problem};
use text_editor_text::{Change, Edit};
use text_editor_window::Effect;

const FILE: FileId = FileId(0);
const SAVE: Call = Call::Save { file: FILE, overwrite: false };
const FORM: Call = Call::Format { file: FILE, imports: true };
const FORM_ALONE: Call = Call::Format { file: FILE, imports: false };

type Lines = fn(usize) -> String;

fn whole(old: &str, new: &str) -> Answer {
    Answer::Change(Change::new(vec![Edit::new(0..old.chars().count(), new)]).unwrap())
}

fn saves(session: &Session) -> usize {
    session.calls.iter().filter(|request| request.call == SAVE).count()
}

/// Presses the keys to save and returns the number of the call for the usual form.
fn save(session: &mut Session) -> u64 {
    session.press("C-x C-s");
    session.last(|call| *call == FORM)
}

#[test]
fn a_file_gets_its_usual_form_before_it_is_saved() {
    let mut session = Session::with("a=1;\nb=2;\n");
    session.press("down end left");
    let format = save(&mut session);
    assert_eq!((saves(&session), session.effects.last()), (0, Some(&Effect::Limit(format))));
    session.reply(format, Ok(whole("a=1;\nb=2;\n", "a = 1;\nb = 2;\n")));
    assert_eq!(session.text(), "a = 1;\nb = 2;\n");
    assert_eq!(session.calls.last().unwrap().call, SAVE);
    assert_eq!(session.editor.document().selections().primary().head, 12);
    session.answer(Ok(Answer::Done));
    assert!(!session.editor.is_modified());
    session.press("C-z");
    assert_eq!(session.text(), "a=1;\nb=2;\n");
}

fn adds(position: usize, text: &str) -> Change {
    Change::new(vec![Edit::new(position..position, text)]).unwrap()
}

#[test]
fn the_imports_come_before_the_usual_form_and_go_with_one_undo() {
    let mut session = Session::with("a=1;\n");
    session.press("end");
    let first = save(&mut session);
    session.reply(first, Ok(Answer::Imports(adds(0, "import a\n"))));
    assert_eq!((session.text().as_str(), saves(&session)), ("import a\na=1;\n", 0));
    let second = session.last(|call| *call == FORM_ALONE);
    assert_eq!(session.effects, [Effect::Limit(first), Effect::Limit(second)]);
    session.reply(second, Ok(whole("import a\na=1;\n", "import a\n\na = 1;\n")));
    assert_eq!(session.text(), "import a\n\na = 1;\n");
    assert_eq!(session.calls.last().unwrap().call, SAVE);
    session.answer(Ok(Answer::Done));
    assert!(!session.editor.is_modified());
    session.press("C-z");
    assert_eq!(session.text(), "a=1;\n");
}

#[test]
fn a_save_keeps_the_imports_when_the_usual_form_fails_or_is_slow() {
    for is_slow in [false, true] {
        let mut session = Session::with("a=1;");
        let first = save(&mut session);
        session.reply(first, Ok(Answer::Imports(adds(0, "import a\n"))));
        let second = session.last(|call| *call == FORM_ALONE);
        if is_slow {
            let effects = session.editor.give_up(second);
            session.take(effects);
        } else {
            session.reply(second, Err(Problem::System("no".into())));
        }
        assert_eq!((session.text().as_str(), saves(&session)), ("import a\na=1;", 1));
    }
}

#[test]
fn typing_during_the_search_for_imports_stays_a_step_of_its_own() {
    let mut session = Session::with("a=1;\n");
    let first = save(&mut session);
    session.press("M-> x");
    session.reply(first, Ok(Answer::Imports(adds(0, "import a\n"))));
    session.press("y");
    let second = session.last(|call| *call == FORM_ALONE);
    session.reply(second, Ok(Answer::Change(adds(9, "\n"))));
    assert_eq!((session.text().as_str(), saves(&session)), ("import a\n\na=1;\nxy", 1));
    let texts = ["import a\na=1;\nxy", "import a\na=1;\nx", "a=1;\nx", "a=1;\n"];
    for text in texts {
        session.press("C-z");
        assert_eq!(session.text(), text);
    }
}

#[test]
fn undo_back_to_the_saved_text_is_not_a_change() {
    let mut session = Session::with("a=1;");
    session.press("x");
    let format = save(&mut session);
    session.reply(format, Ok(whole("xa=1;", "xa = 1;")));
    session.press("y");
    let number = session.last(|call| *call == SAVE);
    session.reply(number, Ok(Answer::Done));
    assert!(session.editor.is_modified());
    session.press("C-z");
    assert_eq!((session.text().as_str(), session.editor.is_modified()), ("xa = 1;", false));
    session.press("C-z");
    assert_eq!((session.text().as_str(), session.editor.is_modified()), ("xa=1;", true));
    session.press("C-z");
    assert_eq!((session.text().as_str(), session.editor.is_modified()), ("a=1;", true));
    session.press("C-S-z C-S-z");
    assert!(!session.editor.is_modified());
    session.effects.clear();
    session.press("C-x C-c");
    assert_eq!(session.effects, [Effect::Quit]);
}

#[test]
fn undo_during_a_save_is_a_change_unless_the_save_fails() {
    for (result, is_modified) in
        [(Ok(Answer::Done), true), (Err(Problem::System("the disk is full".into())), false)]
    {
        let mut session = Session::with("a");
        session.editor.set_formats(false);
        session.press("x C-x C-s C-z");
        assert!(session.editor.is_modified());
        let number = session.last(|call| *call == SAVE);
        session.reply(number, result);
        assert_eq!(session.editor.is_modified(), is_modified);
    }
}

#[test]
fn undo_of_every_change_without_a_save_is_not_a_change() {
    let mut session = Session::with("a");
    session.press("x C-z");
    assert!(!session.editor.is_modified());
    session.press("y");
    assert!(session.editor.is_modified());
}

#[test]
fn a_file_without_a_usual_form_is_saved_as_it_is() {
    for problem in [Problem::NoServer, Problem::Outdated, Problem::System("no".into())] {
        let mut session = Session::with("a=1;");
        let format = save(&mut session);
        session.reply(format, Err(problem));
        assert_eq!((session.text().as_str(), saves(&session)), ("a=1;", 1));
        session.answer(Ok(Answer::Done));
        assert_eq!(session.editor.message(), "Saved /a.rs");
    }
}

#[test]
fn a_save_does_not_wait_for_a_slow_answer() {
    let mut session = Session::with("a=1;");
    let format = save(&mut session);
    let effects = session.editor.give_up(format);
    session.take(effects);
    assert_eq!(saves(&session), 1);
    session.reply(format, Ok(whole("a=1;", "a = 1;")));
    let effects = session.editor.give_up(format);
    session.take(effects);
    assert_eq!((session.text().as_str(), saves(&session)), ("a=1;", 1));
}

#[test]
fn typing_elsewhere_moves_the_usual_form() {
    let mut session = Session::with("a=1;\nb=2;\n");
    let format = save(&mut session);
    session.press("M-> x");
    session.reply(format, Ok(whole("a=1;\nb=2;\n", "a = 1;\nb = 2;\n")));
    assert_eq!(session.text(), "a = 1;\nb = 2;\nx");
    assert_eq!(saves(&session), 1);
}

#[test]
fn typing_at_the_same_place_drops_the_usual_form() {
    let mut session = Session::with("a=1;");
    let format = save(&mut session);
    session.press("right x");
    session.reply(format, Ok(whole("a=1;", "a = 1;")));
    assert_eq!((session.text().as_str(), saves(&session)), ("ax=1;", 1));
}

#[test]
fn two_saves_do_not_race() {
    let mut session = Session::with("a");
    let format = save(&mut session);
    session.press("x C-x C-s");
    session.reply(format, Err(Problem::NoServer));
    session.press("y C-x C-s C-x C-s");
    let formats =
        |session: &Session| session.calls.iter().filter(|request| request.call == FORM).count();
    assert_eq!((saves(&session), formats(&session)), (1, 1));
    let first = session.last(|call| *call == SAVE);
    session.reply(first, Ok(Answer::Done));
    let format = session.last(|call| *call == FORM);
    session.reply(format, Err(Problem::NoServer));
    session.answer(Ok(Answer::Done));
    assert_eq!(saves(&session), 2);
    assert!(!session.editor.is_modified());
}

#[test]
fn an_answer_that_does_not_fit_the_text_is_dropped() {
    let mut session = Session::with("a");
    let format = save(&mut session);
    session.reply(format, Ok(whole("a much longer text", "b")));
    assert_eq!((session.text().as_str(), saves(&session)), ("a", 1));
}

#[test]
fn a_file_that_closes_too_early_is_still_saved() {
    let mut session = Session::with("a=1;");
    session.press("x");
    let format = save(&mut session);
    session.press("C-x k d");
    let calls: Vec<_> = session.calls.iter().rev().take(2).map(|request| &request.call).collect();
    assert_eq!(calls, [&Call::Close { file: FILE }, &SAVE]);
    session.reply(format, Err(Problem::NoServer));
    assert_eq!(saves(&session), 1);
    let save = session.last(|call| *call == SAVE);
    session.reply(save, Err(Problem::System("the disk is full".into())));
    assert_eq!(session.editor.message(), "the disk is full");
}

#[test]
fn the_last_save_of_a_closed_file_is_not_lost() {
    let mut session = Session::with("");
    session.editor.set_formats(false);
    session.press("x C-x C-s y C-x C-s C-x k d");
    assert_eq!(saves(&session), 2);
}

#[test]
fn quitting_waits_for_a_save_that_has_not_begun() {
    let mut session = Session::with("a=1;");
    session.press("x");
    save(&mut session);
    session.effects.clear();
    session.press("C-x C-c y");
    assert_eq!((saves(&session), session.effects.len()), (1, 0));
    session.answer(Ok(Answer::Done));
    assert_eq!(session.effects, [Effect::Quit]);
}

#[test]
fn a_save_without_a_host_starts_a_new_one() {
    let mut session = Session::with("a");
    session.press("x");
    let format = save(&mut session);
    session.reply(format, Err(Problem::NoServer));
    session.editor.disconnect("The host process exited", Duration::ZERO);
    session.effects.clear();
    session.press("C-x C-s");
    assert_eq!(session.editor.message(), "Saving a.rs on a new host");
    assert_eq!(session.effects, [Effect::StartHost]);
    session.editor.disconnect("The host process exited", Duration::ZERO);
    assert_eq!(session.editor.message(), "The host process exited, so a.rs is not saved");
    session.effects.clear();
    session.press("C-x C-c y");
    assert_eq!(session.effects, [Effect::Quit]);
}

#[test]
fn quitting_stops_when_the_last_save_fails_or_the_user_goes_on() {
    let mut session = Session::with("a=1;");
    session.press("x");
    save(&mut session);
    session.effects.clear();
    session.press("C-x C-c y");
    session.answer(Err(Problem::System("the disk is full".into())));
    assert_eq!(session.effects, []);
    assert_eq!(session.editor.message(), "the disk is full");

    save(&mut session);
    session.effects.clear();
    session.press("C-x C-c y z");
    let save = session.last(|call| *call == SAVE);
    session.reply(save, Ok(Answer::Done));
    assert_eq!(session.effects, []);
    session.press("C-x C-c y");
    assert_eq!(session.effects, [Effect::Quit]);
}

#[test]
fn a_file_that_changed_on_disk_takes_no_letter_from_the_text() {
    let mut session = Session::with("");
    session.press("x");
    let format = save(&mut session);
    session.reply(format, Err(Problem::NoServer));
    session.answer(Err(Problem::ChangedOnDisk));
    assert!(session.editor.message().starts_with("a.rs changed on disk"));
    session.press("y");
    assert_eq!((session.text().as_str(), saves(&session)), ("xy", 1));
    session.press("C-x C-s");
    let label = &session.editor.prompt().unwrap().label;
    assert_eq!(label, "a.rs changed on disk. Overwrite it? (y/n) ");
    session.press("y");
    let overwrite = Call::Save { file: FILE, overwrite: true };
    assert_eq!(session.calls.last().unwrap().call, overwrite);
}

#[test]
fn a_late_problem_with_the_usual_form_is_not_told() {
    let mut session = Session::with("a=1;");
    let format = save(&mut session);
    let effects = session.editor.give_up(format);
    session.take(effects);
    session.answer(Ok(Answer::Done));
    session.reply(format, Err(Problem::System("content modified".into())));
    assert_eq!(session.editor.message(), "Saved /a.rs");
}

#[test]
fn a_usual_form_above_the_view_does_not_move_the_view() {
    let text = "a\n".repeat(60);
    let mut session = Session::with(&text);
    session.editor.screen(10, 40);
    session.editor.scroll(30);
    let format = save(&mut session);
    session.editor.screen(10, 40);
    session.editor.scroll(30);
    let top = session.editor.screen(10, 40).rows[0].line;
    let change = Change::new(vec![Edit::new(2..2, "b\nb\n")]).unwrap();
    session.reply(format, Ok(Answer::Change(change)));
    assert_eq!(session.editor.screen(10, 40).rows[0].line, top + 2);
}

#[test]
fn the_cursor_keeps_its_place_in_a_long_file() {
    let lines = |change: Lines| (0..2500).map(change).collect::<String>();
    let cases: [[Lines; 2]; 3] = [
        [
            |line| if line % 2499 == 0 { "a=1;\n".into() } else { "same\n".into() },
            |line| if line % 2499 == 0 { "\na = 1;\n".into() } else { "same\n".into() },
        ],
        [|line| format!("a{line}=1;\n"), |line| format!("    a{line} = 1;\n")],
        [|line| format!("a{line}='b'\n"), |line| format!("a{line}=\"b\"\n")],
    ];
    for case in cases {
        let [old, new] = case.map(lines);
        let mut session = Session::with(&old);
        for _ in 0..900 {
            session.press("down");
        }
        let line = |session: &mut Session| session.editor.screen(20, 40).mode.place;
        assert_eq!(line(&mut session), Some((901, 1)));
        let here = session.editor.document().text().line(900);
        let format = save(&mut session);
        session.reply(format, Ok(whole(&old, &new)));
        assert_eq!(session.text(), new);
        let place = line(&mut session);
        let number = place.unwrap().0 - 1;
        let letters = |line: Option<String>| line.unwrap().replace([' ', '\'', '"'], "");
        let now = session.editor.document().text().line(number);
        assert_eq!(letters(now), letters(here), "{place:?}");
        assert!((900..=901).contains(&number), "{place:?}");
    }
}

#[test]
fn an_added_import_leaves_the_start_of_a_short_file_in_sight() {
    let mut session = Session::with("one\ntwo\nthree");
    session.editor.set_size(20, 40);
    session.press("M->");
    session.editor.screen(20, 40);
    session.press("x C-x C-s");
    let format = session.calls.last().unwrap().id;
    let change = Change::new(vec![Edit::new(4..4, "import\n\n")]).unwrap();
    session.reply(format, Ok(Answer::Change(change)));
    let screen = session.editor.screen(20, 40);
    assert_eq!((screen.rows[0].line, screen.rows.len()), (1, 5));
}
