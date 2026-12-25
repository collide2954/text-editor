#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod session;

use std::ops::Range;

use session::Session;
use text_editor_protocol::{Answer, Call, Entry, Event, FileId, Kind, Problem, Span};
use text_editor_text::{Change, Edit};
use text_editor_window::ListPane;

const FILE: FileId = FileId(0);

fn entry(label: &str, range: Range<usize>) -> Entry {
    Entry {
        label: label.into(),
        detail: "u8".into(),
        filter: label.into(),
        range,
        text: label.into(),
        stops: Vec::new(),
    }
}

fn entries(labels: &[&str], range: &Range<usize>) -> Answer {
    let entries = labels.iter().map(|label| entry(label, range.clone())).collect();
    Answer::Entries { list: 7, entries }
}

fn asks(session: &Session) -> usize {
    session.calls.iter().filter(|request| matches!(request.call, Call::Complete { .. })).count()
}

fn answer(session: &mut Session, result: Result<Answer, Problem>) {
    let call = session.last(|call| matches!(call, Call::Complete { .. }));
    session.reply(call, result);
}

fn list(session: &mut Session) -> Option<ListPane> {
    session.editor.screen(20, 60).list
}

fn labels(session: &mut Session) -> Vec<String> {
    let entries = list(session).map_or_default(|list| list.entries);
    entries.into_iter().map(|(label, _)| label).collect()
}

/// A file after the letter `p`, with a list of these names.
fn listing(names: &[&str]) -> Session {
    let mut session = Session::with("");
    session.press("p");
    answer(&mut session, Ok(entries(names, &(0..1))));
    session
}

/// A file with `push(value, more)` from a list, and the call for its import.
fn with_places() -> (Session, u64) {
    let mut session = Session::with("");
    session.press("p");
    let text = "push(value, more)".into();
    let entry = Entry { text, stops: vec![5..10, 12..16, 17..17], ..entry("push", 0..1) };
    answer(&mut session, Ok(Answer::Entries { list: 7, entries: vec![entry] }));
    session.press("TAB");
    let import = session.last(|call| matches!(call, Call::Import { .. }));
    (session, import)
}

fn selected(session: &Session) -> Range<usize> {
    session.editor.document().selections().primary().range()
}

fn import() -> Answer {
    Answer::Change(Change::new(vec![Edit::new(0..0, "use a;\n")]).unwrap())
}

#[test]
fn a_list_opens_while_a_name_is_typed_and_gets_shorter() {
    let mut session = Session::with("");
    session.press("p");
    assert_eq!(session.calls.last().unwrap().call, Call::Complete { file: FILE, position: 1 });
    session.press("u");
    assert_eq!(asks(&session), 1);
    answer(&mut session, Ok(entries(&["pop", "Push", "push", "ap_u", "put"], &(0..1))));
    assert_eq!(labels(&mut session), ["push", "put", "Push", "ap_u"]);
    session.press("t");
    assert_eq!(labels(&mut session), ["put"]);
    session.press("DEL");
    assert_eq!(labels(&mut session).len(), 4);
}

#[test]
fn more_letters_bring_names_that_were_left_out() {
    let mut session = listing(&["pop", "push", "put"]);
    session.press("u");
    assert_eq!((labels(&mut session), asks(&session)), (vec!["push".into(), "put".into()], 2));
    session.press("down");
    answer(&mut session, Ok(entries(&["pub_use", "push", "put"], &(0..2))));
    let shown = list(&mut session).unwrap();
    assert_eq!((labels(&mut session).len(), shown.chosen), (3, 2));
    session.press("s");
    answer(&mut session, Err(Problem::Outdated));
    assert_eq!(labels(&mut session), ["push", "pub_use"]);
}

#[test]
fn a_click_on_a_row_of_the_list_accepts_it() {
    let names: Vec<_> = (10..30).map(|number| format!("p{number}")).collect();
    let names: Vec<_> = names.iter().map(String::as_str).collect();
    let click = |session: &mut Session, row| {
        session.calls.clear();
        let effects = session.editor.click_list(row);
        session.take(effects);
    };
    let mut session = listing(&names);
    click(&mut session, 2);
    assert_eq!((session.text().as_str(), list(&mut session)), ("p12", None));
    assert_eq!(session.editor.document().selections().primary().range(), 3..3);
    assert_eq!(session.calls[0].call, Call::Import { file: FILE, list: 7, entry: 2 });
    // The list scrolls after its last visible row.
    let mut session = listing(&names);
    for _ in 0..12 {
        session.press("down");
    }
    assert_eq!(labels(&mut session)[0], "p13");
    click(&mut session, 0);
    assert_eq!(session.text(), "p13");
    let mut session = listing(&names[..2]);
    click(&mut session, 2);
    assert_eq!((session.text().as_str(), labels(&mut session).len()), ("p", 2));
    // Without a list, the click has no effect.
    session.press("C-g");
    click(&mut session, 0);
    assert_eq!((session.text().as_str(), session.calls.len()), ("p", 0));
}

#[test]
fn a_dot_and_two_colons_open_a_list() {
    let mut session = Session::with("");
    session.press("a . b : c : :");
    let calls = session.calls.iter().filter_map(|request| match request.call {
        Call::Complete { position, .. } => Some(position),
        _ => None,
    });
    assert_eq!(calls.collect::<Vec<_>>(), [1, 2, 5, 7]);
    answer(&mut session, Ok(entries(&["one", "two"], &(7..7))));
    assert_eq!(labels(&mut session), ["one", "two"]);
    session.press("t");
    assert_eq!(labels(&mut session), ["two"]);
}

#[test]
fn a_list_that_runs_empty_is_asked_for_again() {
    let mut session = listing(&["pop"]);
    session.press("u");
    assert_eq!((list(&mut session), asks(&session)), (None, 2));
    answer(&mut session, Ok(entries(&["push"], &(0..2))));
    assert_eq!(labels(&mut session), ["push"]);
}

#[test]
fn an_answer_that_comes_too_late_is_asked_for_again() {
    for late in [Err(Problem::Outdated), Ok(entries(&["pop"], &(0..1)))] {
        let mut session = Session::with("");
        session.press("p u");
        answer(&mut session, late);
        assert_eq!((list(&mut session), asks(&session)), (None, 2));
        answer(&mut session, Err(Problem::Outdated));
        assert_eq!(asks(&session), 2);
    }
}

#[test]
fn a_list_for_a_name_that_the_cursor_left_does_not_open() {
    for keys in ["SPC", "RET", "left", "C-g", "M-x", "DEL", "C-x h"] {
        let mut session = Session::with("");
        session.press("p");
        session.press(keys);
        answer(&mut session, Ok(entries(&["push"], &(0..1))));
        session.press("ESC");
        assert_eq!(list(&mut session), None, "{keys}");
    }
}

#[test]
fn a_list_closes_when_something_else_happens() {
    for keys in ["SPC", "RET", "left", "C-g", "ESC", "(", "DEL", "C-e", "C-x C-s"] {
        let mut session = listing(&["push"]);
        assert!(list(&mut session).is_some());
        session.press(keys);
        assert_eq!(list(&mut session), None, "{keys}");
    }
    let mut session = listing(&["push"]);
    session.editor.click(0, 0, false);
    assert_eq!(list(&mut session), None);
}

#[test]
fn return_makes_a_new_line_and_tab_accepts() {
    let mut session = listing(&["push"]);
    session.press("RET");
    assert_eq!(session.text(), "p\n");
    let mut session = listing(&["pop", "push", "put"]);
    session.press("C-n down C-p TAB");
    assert_eq!(session.text(), "push");
    assert_eq!(selected(&session), 4..4);
    let calls: Vec<_> = session.calls.iter().rev().take(2).map(|request| &request.call).collect();
    assert_eq!(*calls[1], Call::Import { file: FILE, list: 7, entry: 1 });
    assert!(matches!(calls[0], Call::Edit { .. }));
    session.press("TAB");
    assert_eq!(session.text(), "push    ");
}

#[test]
fn the_choice_goes_around_at_the_ends() {
    let mut session = listing(&["pop", "push", "put"]);
    session.press("up");
    assert_eq!(list(&mut session).unwrap().chosen, 2);
    session.press("down");
    assert_eq!(list(&mut session).unwrap().chosen, 0);
}

#[test]
fn an_entry_replaces_what_was_typed_since_the_call() {
    let mut session = Session::with("a.x(b)");
    session.press("right right p");
    let call = session.last(|call| matches!(call, Call::Complete { .. }));
    session.press("u");
    session.reply(call, Ok(entries(&["push"], &(2..3))));
    session.press("s TAB");
    assert_eq!(session.text(), "a.pushx(b)");
}

#[test]
fn tab_goes_through_the_places_of_an_entry() {
    let (mut session, _) = with_places();
    assert_eq!((session.text().as_str(), selected(&session)), ("push(value, more)", 5..10));
    session.press("1 2 TAB");
    assert_eq!((session.text().as_str(), selected(&session)), ("push(12, more)", 9..13));
    session.press("S-TAB");
    assert_eq!(selected(&session), 5..7);
    session.press("S-TAB");
    assert_eq!(selected(&session), 5..7);
    session.press("TAB 3 TAB ; TAB");
    assert_eq!(session.text(), "push(12, 3);    ");
}

#[test]
fn places_end_when_the_cursor_leaves_them() {
    for keys in ["C-e", "C-g", "C-z", "C-S-down"] {
        let (mut session, _) = with_places();
        session.press(keys);
        session.press("TAB");
        assert!(session.text().contains("    "), "{keys}");
    }
}

#[test]
fn a_list_in_a_place_keeps_the_other_places() {
    let (mut session, _) = with_places();
    session.press("a");
    answer(&mut session, Ok(entries(&["amount"], &(5..6))));
    session.press("TAB TAB");
    assert_eq!((session.text().as_str(), selected(&session)), ("push(amount, more)", 13..17));
}

#[test]
fn an_import_comes_later_and_is_undone_with_its_entry() {
    let (mut session, call) = with_places();
    session.reply(call, Ok(import()));
    assert_eq!(session.text(), "use a;\npush(value, more)");
    assert_eq!(selected(&session), 12..17);
    session.press("1 TAB");
    assert_eq!(selected(&session), 15..19);
    session.press("C-z");
    assert_eq!(session.text(), "use a;\npush(value, more)");
    session.press("C-z");
    assert_eq!(session.text(), "p");
}

#[test]
fn an_import_does_not_break_what_is_typed_meanwhile() {
    let (mut session, call) = with_places();
    session.press("1 2");
    session.reply(call, Ok(import()));
    session.press("3 TAB x");
    assert_eq!(session.text(), "use a;\npush(123, x)");
}

#[test]
fn an_import_without_its_entry_is_dropped() {
    let (mut session, call) = with_places();
    session.press("C-z");
    session.reply(call, Ok(import()));
    assert_eq!(session.text(), "p");
}

#[test]
fn several_cursors_open_no_list() {
    let mut session = Session::with("\n");
    session.press("C-S-down p");
    assert_eq!(asks(&session), 0);
}

#[test]
fn comments_and_texts_open_no_list() {
    let cases = [
        ("// a", Kind::Comment, 4, "SPC b", 0),
        ("\"a\"", Kind::Text, 2, "b .", 0),
        ("\"a\"", Kind::Text, 3, ".", 1),
        ("/* a */", Kind::Comment, 7, "b", 1),
    ];
    for (text, kind, column, keys, expected) in cases {
        let mut session = Session::with(text);
        let end = u32::try_from(text.len()).unwrap();
        let lines = vec![vec![Span { start: 0, end, kind }]];
        session.editor.hear(Event::Colors { file: FILE, edits: 0, first: 0, removed: 0, lines });
        for _ in 0..column {
            session.press("right");
        }
        for key in keys.split(' ') {
            session.press(key);
            let end = u32::try_from(session.text().len()).unwrap();
            let edits = u64::try_from(session.calls.len()).unwrap();
            let lines = vec![vec![Span { start: 0, end, kind }]];
            let colors = Event::Colors { file: FILE, edits, first: 0, removed: 1, lines };
            if expected == 0 {
                session.editor.hear(colors);
            }
        }
        assert_eq!(asks(&session), expected, "{text} {keys}");
    }
}

#[test]
fn a_number_opens_no_list() {
    let mut session = Session::with("");
    session.press("1 2 u");
    assert_eq!(asks(&session), 0);
}

#[test]
fn the_list_is_under_the_name_or_above_it() {
    let mut session = Session::with(&"\n".repeat(19));
    session.press("SPC SPC p");
    let names: Vec<_> = (0..12).map(|number| format!("p{number}")).collect();
    let names: Vec<_> = names.iter().map(String::as_str).collect();
    answer(&mut session, Ok(entries(&names, &(2..3))));
    let pane = list(&mut session).unwrap();
    assert_eq!((pane.row, pane.cell, pane.width, pane.entries.len()), (1, 2, 7, 10));
    session.press("up");
    let pane = list(&mut session).unwrap();
    assert_eq!((pane.chosen, pane.entries[9].0.as_str()), (9, "p11"));

    session.press("M-> SPC p");
    let start = session.text().len() - 1;
    answer(&mut session, Ok(entries(&names, &(start..start + 1))));
    let pane = list(&mut session).unwrap();
    assert_eq!((pane.row, pane.cell, pane.entries.len()), (9, 1, 10));
}

#[test]
fn a_long_entry_is_cut() {
    let mut session = Session::with("");
    session.press("p");
    let entry = Entry { detail: "d".repeat(90), ..entry(&"p".repeat(50), 0..1) };
    answer(&mut session, Ok(Answer::Entries { list: 7, entries: vec![entry] }));
    let pane = list(&mut session).unwrap();
    assert_eq!((pane.cell, pane.width), (0, 60));
    assert_eq!(pane.entries[0].1.chars().count(), 8);
    assert!(pane.entries[0].1.ends_with('\u{2026}'));
}

#[test]
fn an_import_stays_with_its_entry_when_later_letters_are_undone() {
    let (mut session, call) = with_places();
    session.press("1 C-z");
    session.reply(call, Ok(import()));
    assert_eq!(session.text(), "use a;\npush(value, more)");

    let (mut session, call) = with_places();
    session.press("C-e ;");
    session.reply(call, Ok(import()));
    session.press("C-z C-z");
    assert_eq!(session.text(), "push(value, more)");
    session.press("C-z");
    assert_eq!(session.text(), "p");
}

#[test]
fn an_import_after_a_save_is_a_change() {
    let (mut session, call) = with_places();
    session.editor.set_formats(false);
    session.press("C-x C-s");
    session.answer(Ok(Answer::Done));
    session.reply(call, Ok(import()));
    assert_eq!(session.text(), "use a;\npush(value, more)");
    assert!(session.editor.is_modified());
    session.press("C-z");
    assert_eq!(
        (session.text().as_str(), session.editor.is_modified()),
        ("push(value, more)", false)
    );
}

#[test]
fn shift_and_tab_leave_a_list_for_the_place_before() {
    let (mut session, _) = with_places();
    session.press("TAB x");
    answer(&mut session, Ok(entries(&["xor"], &(12..13))));
    assert!(list(&mut session).is_some());
    session.press("S-TAB");
    assert_eq!((session.text().as_str(), selected(&session)), ("push(value, x)", 5..10));
    assert_eq!(list(&mut session), None);

    let mut session = listing(&["push"]);
    session.press("S-TAB");
    assert_eq!((session.text().as_str(), list(&mut session)), ("p", None));
}

#[test]
fn a_problem_with_an_import_that_nobody_needs_is_not_told() {
    let (mut session, call) = with_places();
    session.press("C-z");
    session.reply(call, Err(Problem::System("content modified".into())));
    assert_eq!(session.editor.message(), "");
}

#[test]
fn the_cursor_stays_on_its_row_when_an_import_comes() {
    for ups in [0, 9] {
        let mut session = Session::with(&"\n".repeat(60));
        session.editor.screen(20, 60);
        for _ in 0..19 - ups {
            session.press("down");
        }
        session.press("p");
        let start = 19 - ups;
        answer(&mut session, Ok(entries(&["push"], &(start..start + 1))));
        session.press("TAB");
        let row = |session: &mut Session| {
            let rows = session.editor.screen(20, 60).rows;
            rows.iter().position(|row| !row.cursors.is_empty())
        };
        assert_eq!(row(&mut session), Some(start));
        let call = session.last(|call| matches!(call, Call::Import { .. }));
        session.reply(call, Ok(import()));
        assert_eq!(row(&mut session), Some(start));
    }
}

#[test]
fn the_cursor_is_visible_after_a_click_on_a_long_completion() {
    let accepted = |accept: fn(&mut Session)| {
        let mut session = Session::with("");
        session.editor.screen(20, 60);
        session.press("p");
        answer(&mut session, Ok(entries(&[&format!("p{}", "u".repeat(80))], &(0..1))));
        session.editor.screen(20, 60);
        accept(&mut session);
        session.editor.screen(20, 60).rows[0].cursors.clone()
    };
    let pressed = accepted(|session| session.press("TAB"));
    assert_eq!(pressed, [59]);
    let clicked = accepted(|session| {
        let effects = session.editor.click_list(0);
        session.take(effects);
    });
    assert_eq!(clicked, pressed);
}
