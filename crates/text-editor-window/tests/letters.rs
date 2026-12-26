//! `go-to-letters`, which labels places on the screen.
#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod session;

use session::Session;
use session::listing::{lines, listing};
use text_editor_protocol::{Answer, Passage};
use text_editor_text::{Change, Edit};
use text_editor_window::{Effect, Row, Screen};

fn session(text: &str) -> Session {
    let mut session = Session::with(text);
    session.editor.set_size(12, 40);
    screen(&mut session);
    session
}

fn screen(session: &mut Session) -> Screen {
    session.editor.screen(12, 40)
}

/// The line, the cell and the text of each label.
fn labels(rows: &[Row]) -> Vec<(usize, usize, &str)> {
    let labels = rows.iter().flat_map(|row| row.labels.iter().map(move |label| (row.line, label)));
    labels.map(|(line, label)| (line, label.cell, label.text.as_str())).collect()
}

fn head(session: &Session) -> usize {
    session.editor.document().selections().primary().head
}

#[test]
fn each_place_with_the_two_letters_has_a_label_that_jumps_there_and_back() {
    let mut session = session("the cat\nthat THing\nbath");
    session.press("C-e C-'");
    assert_eq!(screen(&mut session).bottom, "Go to letters: ");
    session.press("t");
    assert_eq!(
        (labels(&screen(&mut session).rows), screen(&mut session).wants_key),
        (vec![], false)
    );
    session.press("h");
    let shown = screen(&mut session);
    // The nearest place has the first letter.
    assert_eq!(labels(&shown.rows), [(1, 0, "d"), (2, 0, "a"), (2, 5, "s"), (3, 2, "f")]);
    assert!(shown.wants_key && shown.rows[..3].iter().all(|row| row.is_dimmed));
    assert_eq!(shown.rows[1].text(), " hat  Hing");
    session.press("f");
    assert_eq!((head(&session), session.editor.prompt()), (21, None));
    let shown = screen(&mut session);
    assert!(labels(&shown.rows).is_empty() && shown.rows.iter().all(|row| !row.is_dimmed));
    session.press("M-,");
    assert_eq!(head(&session), 7);
}

#[test]
fn an_uppercase_letter_finds_only_its_own_case() {
    let mut session = session("- the cat THing");
    session.press("C-' T H");
    assert_eq!((head(&session), session.editor.prompt()), (10, None));
}

#[test]
fn a_single_place_needs_no_label_and_none_leaves_the_cursor() {
    let mut session = session("one two");
    session.press("M-g c t w");
    assert_eq!((head(&session), session.editor.prompt()), (4, None));
    // The place at the cursor does not count.
    session.press("M-g c t w");
    assert_eq!((head(&session), session.editor.message()), (4, "Not on the screen: tw"));
    session.press("x");
    assert_eq!(session.text(), "one xtwo");
}

#[test]
fn only_the_places_on_the_screen_count() {
    let text = format!("start\n{}ab\n", "ab\n".repeat(30));
    let mut session = session(&text);
    session.press("C-' a b");
    assert_eq!(labels(&screen(&mut session).rows).len(), 11);
    session.press("C-g");
    // The second match starts at cell 45, right of the window.
    let mut session = self::session(&format!("x ab{}ab", " ".repeat(41)));
    session.press("C-' a b");
    assert_eq!((head(&session), session.editor.prompt()), (2, None));
}

#[test]
fn many_places_have_labels_of_two_letters() {
    let mut session = session(&"ab ab ab ab\n".repeat(12));
    session.press("C-' a b");
    let shown = screen(&mut session);
    let all = labels(&shown.rows);
    let far = all.last().unwrap().2.to_owned();
    assert_eq!((all.len(), far.len()), (47, 2));
    let (first, second) = far.split_at(1);
    session.press(first);
    let shown = screen(&mut session);
    let rest = labels(&shown.rows);
    assert!(rest.len() > 1 && rest.iter().all(|label| label.2.len() == 1), "{rest:?}");
    // Backspace takes back a letter of the label, and then one of the two letters.
    session.press("DEL");
    assert_eq!(labels(&screen(&mut session).rows).len(), 47);
    session.press(first);
    session.press(second);
    assert_eq!((head(&session), session.editor.prompt()), (141, None));
}

#[test]
fn a_letter_without_a_label_does_nothing_and_another_command_closes_the_prompt() {
    let mut session = session("ab ab ab");
    session.press("C-' a b z");
    assert_eq!(labels(&screen(&mut session).rows), [(1, 3, "a"), (1, 6, "s")]);
    // Caps Lock does not matter for a label.
    session.press("S");
    assert_eq!(head(&session), 6);
    session.press("C-' a b C-a");
    assert_eq!((head(&session), session.editor.prompt()), (0, None));
    session.press("C-' a b ESC");
    assert_eq!((head(&session), session.editor.prompt()), (0, None));
    session.press("C-' a DEL a b");
    assert_eq!(labels(&screen(&mut session).rows).len(), 2);
    session.editor.click(0, 1, false);
    assert_eq!((head(&session), session.editor.prompt()), (1, None));
}

#[test]
fn the_mark_extends_the_selection_to_the_label() {
    let mut session = session("one two");
    session.press("C-f C-SPC C-' t w");
    let selection = session.editor.document().selections().primary();
    assert_eq!((selection.anchor, selection.head), (1, 4));
}

#[test]
fn a_change_of_the_text_moves_the_labels_and_never_the_jump_to_another_place() {
    let mut session = session("x\nab ab");
    session.press("C-x C-s");
    let format = session.calls.last().unwrap().id;
    session.press("C-' a b");
    assert_eq!(labels(&screen(&mut session).rows), [(2, 0, "a"), (2, 3, "s")]);
    let edits = vec![Edit { range: 4..5, text: "\n\n".into() }];
    session.reply(format, Ok(Answer::Change(Change::new(edits).unwrap())));
    // The user has not seen the new labels, so the first key after the change does not jump.
    session.press("s");
    assert_eq!(head(&session), 0);
    assert_eq!(labels(&screen(&mut session).rows), [(2, 0, "a"), (4, 0, "s")]);
    session.press("s");
    assert_eq!(head(&session), 6);
}

#[test]
fn a_scroll_labels_the_new_places() {
    let mut session = session(&"ab\n".repeat(40));
    session.press("C-' a b");
    screen(&mut session);
    session.editor.scroll(20);
    let shown = screen(&mut session);
    assert_eq!(labels(&shown.rows).first().map(|label| label.0), Some(21));
    assert_eq!(labels(&shown.rows).len(), 12);
    session.editor.set_size(12, 30);
    assert_eq!(session.editor.prompt(), None);
}

#[test]
fn wide_characters_and_tabs_do_not_shift_the_labels() {
    let mut session = session("\u{6f22}\u{5b57}\tab \u{6f22}\u{5b57}");
    session.press("C-e C-'");
    session.write("\u{6f22}\u{5b57}");
    let shown = screen(&mut session);
    assert_eq!(labels(&shown.rows), [(1, 0, "s"), (1, 11, "a")]);
    // The label takes the place of the whole character.
    assert_eq!(shown.rows[0].text(), "  \u{5b57}    ab   \u{5b57}");
}

#[test]
fn a_listing_and_a_read_only_document_have_labels_too() {
    let mut session = listing();
    lines(&mut session);
    session.press("C-' . r");
    let rows = session.editor.screen(20, 60).rows;
    let count = labels(&rows).len();
    assert!(count > 1 && rows.iter().all(|row| row.is_dimmed), "{count}");
    session.press("ESC");

    let mut session = self::session("one");
    session.press("C-h .");
    let text = vec![Passage { text: "ab one ab two ab".into(), ..Passage::default() }];
    session.answer(Ok(Answer::Description { title: "one".into(), text }));
    screen(&mut session);
    session.press("C-' a b");
    let shown = screen(&mut session);
    let pane = shown.documentation.unwrap();
    assert_eq!(labels(&pane.rows).len(), 3);
    assert!(labels(&shown.rows).is_empty() && shown.rows.iter().all(|row| !row.is_dimmed));
}

#[test]
fn a_terminal_has_no_labels() {
    let mut session = session("one");
    session.press("C-x t");
    session.press("M-x");
    session.write("go-to-letters");
    session.press("RET");
    assert_eq!(session.editor.message(), "Press C-x o to switch to the file first");
}

#[test]
fn a_paste_types_the_letters_but_no_label() {
    let mut session = session("one two");
    session.press("C-' t");
    let effects: Vec<Effect> = session.editor.paste("wo");
    session.take(effects);
    assert_eq!((head(&session), session.text().as_str()), (4, "one two"));
    let mut session = self::session("ab ab ab");
    session.press("C-'");
    let effects = session.editor.paste("aba");
    session.take(effects);
    assert_eq!(labels(&screen(&mut session).rows).len(), 2);
}
