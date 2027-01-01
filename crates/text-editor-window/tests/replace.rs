//! `replace`, which shows each new text before the change.
#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod session;

use session::Session;
use session::listing::{lines, listing, names};
use text_editor_protocol::{Answer, Event, FileId};
use text_editor_text::{Change, Edit};
use text_editor_window::{Row, Screen};

const ROWS: usize = 12;
const CELLS: usize = 60;

fn session(text: &str) -> Session {
    let mut session = Session::with(text);
    session.editor.set_size(ROWS, CELLS);
    screen(&mut session);
    session
}

fn screen(session: &mut Session) -> Screen {
    session.editor.screen(ROWS, CELLS)
}

/// The label and the input of the prompt.
fn bottom(session: &mut Session) -> String {
    screen(session).bottom
}

fn cursor(session: &Session) -> usize {
    session.editor.document().selections().primary().head
}

/// The number of the current match and of all matches, or the problem.
fn count(session: &mut Session) -> String {
    screen(session).note
}

/// A row as text, with the old texts in brackets and the new ones in braces. The current match has a
/// star.
fn drawn(row: &Row) -> String {
    let mut cells: Vec<(usize, u8, String)> = Vec::new();
    let texts = row.parts.iter().map(|part| (part.cell, part.text.clone()));
    let pieces = row.pieces.iter().map(|piece| (piece.cell, piece.text.clone()));
    cells.extend(texts.chain(pieces).map(|(cell, text)| (cell, 2, text)));
    cells.extend(row.added.iter().map(|part| (part.cell, 2, format!("{{{}}}", part.text))));
    cells.extend(
        row.struck
            .iter()
            .flat_map(|own| [(own.start, 1, "[".to_owned()), (own.end, 0, "]".to_owned())]),
    );
    let current = row.found.iter().filter(|found| found.is_current);
    cells.extend(current.map(|found| (found.cells.start, 0, "*".to_owned())));
    cells.sort();
    cells.into_iter().map(|(_, _, text)| text).collect()
}

fn rows(session: &mut Session) -> Vec<String> {
    screen(session).rows.iter().map(drawn).collect()
}

#[test]
fn each_match_shows_its_new_text_before_the_change() {
    let mut session = session("foo = 1\nlet Foo = foo;");
    session.press("M-%");
    session.write("foo");
    assert_eq!(
        (bottom(&mut session), count(&mut session)),
        ("Replace: foo".into(), "1 of 3".into())
    );
    session.press("RET");
    assert_eq!(bottom(&mut session), "Replace foo with: ");
    assert_eq!(rows(&mut session), ["*[foo] = 1", "let [Foo] = [foo];"]);
    session.write("bars");
    assert_eq!(rows(&mut session), ["*[foo]{bars} = 1", "let [Foo]{Bars} = [foo]{bars};"]);
    assert_eq!(session.text(), "foo = 1\nlet Foo = foo;");
    assert_eq!(count(&mut session), "1 of 3");
}

#[test]
fn enter_replaces_one_match_and_goes_on() {
    let mut session = session("foo foo foo");
    session.press("M-% f o o RET b RET");
    assert_eq!((session.text().as_str(), cursor(&session)), ("b foo foo", 2));
    assert_eq!(rows(&mut session), ["b *[foo]{b} [foo]{b}"]);
    session.press("C-s RET");
    assert_eq!((session.text().as_str(), cursor(&session)), ("b foo b", 2));
    session.press("c RET");
    assert_eq!((session.text().as_str(), cursor(&session)), ("b bc b", 4));
    assert_eq!(session.editor.prompt(), None);
    assert_eq!(session.editor.message(), "Replaced 3 matches");
    for old in ["b foo b", "b foo foo", "foo foo foo"] {
        session.press("C-/");
        assert_eq!(session.text(), old);
    }
}

#[test]
fn control_enter_replaces_all_with_one_undo() {
    let text = "foo foo\n".repeat(1000);
    let mut session = session(&text);
    session.press("C-n C-n C-f M-% f o o RET b C-RET");
    assert_eq!(session.text(), "b b\n".repeat(1000));
    assert_eq!(session.editor.message(), "Replaced 2000 matches");
    let place = session.editor.document().text().place(cursor(&session));
    assert_eq!((session.editor.prompt(), place.line), (None, 2));
    session.press("C-/");
    assert_eq!(session.text(), text);
}

#[test]
fn a_new_text_with_the_old_one_is_not_replaced_again() {
    let mut session = session("a a");
    session.press("M-% a RET a a RET");
    assert_eq!((session.text().as_str(), count(&mut session).as_str()), ("aa a", "1 of 1"));
    session.press("RET");
    assert_eq!((session.text().as_str(), session.editor.prompt()), ("aa aa", None));
}

#[test]
fn an_empty_new_text_deletes() {
    let mut session = session("one two one");
    session.press("M-% o n e RET C-RET");
    assert_eq!(session.text(), " two ");
}

#[test]
fn cancel_returns_to_the_start() {
    let mut session = session("one two one");
    session.press("C-f M-% o n e RET");
    assert_eq!(cursor(&session), 8);
    session.press("x RET");
    assert_eq!((session.text().as_str(), cursor(&session)), ("one two x", 0));
    session.press("C-g");
    assert_eq!((session.editor.prompt(), cursor(&session)), (None, 1));
    assert_eq!(session.editor.message(), "Replaced one match");
    session.press("M-% o n e RET C-g");
    assert_eq!((session.editor.message(), cursor(&session)), ("", 1));
}

#[test]
fn the_keys_of_the_search_skip_a_match() {
    let mut session = session("a b a b a");
    session.press("M-% a RET x C-s C-s");
    assert_eq!((count(&mut session).as_str(), cursor(&session)), ("3 of 3", 8));
    session.press("C-s");
    assert_eq!((count(&mut session).as_str(), cursor(&session)), ("1 of 3", 0));
    session.press("C-r C-r RET");
    assert_eq!((session.text().as_str(), cursor(&session)), ("a b x b a", 8));
}

#[test]
fn a_selection_limits_the_replacement() {
    let mut session = session("a a\na a\na a");
    session.press("C-n C-SPC C-e M-% a");
    assert_eq!(
        (bottom(&mut session), count(&mut session)),
        ("Replace in selection: a".into(), "1 of 2".into(),)
    );
    session.press("RET x C-RET");
    assert_eq!(session.text(), "a a\nx x\na a");
    let selections = session.editor.document().selections();
    assert!(selections.primary().is_empty());
}

#[test]
fn a_search_continues_as_a_replacement() {
    let mut session = session("one two one");
    session.press("C-s o n e C-s M-%");
    assert_eq!((bottom(&mut session), cursor(&session)), ("Replace one with: ".into(), 8));
    session.press("x C-RET");
    assert_eq!(session.text(), "x two x");
}

#[test]
fn an_empty_input_repeats_the_last_search() {
    let mut session = session("one two one");
    session.press("M-% RET");
    assert_eq!(
        (bottom(&mut session), count(&mut session)),
        ("Replace: ".into(), "No earlier search".into(),)
    );
    session.press("C-g C-s t w o RET M-% RET");
    assert_eq!(bottom(&mut session), "Replace two with: ");
}

#[test]
fn a_regular_expression_has_groups_and_problems() {
    let mut session = session("key = value");
    session.press("M-% M-r");
    session.write("(\\w+) = (\\w+)");
    assert_eq!(bottom(&mut session), "Replace regex: (\\w+) = (\\w+)");
    session.press("RET");
    session.write("$2 = $3");
    assert_eq!(count(&mut session), "Group 3 is not in the search");
    assert_eq!(rows(&mut session), ["*[key = value]"]);
    session.press("RET");
    assert_eq!(session.text(), "key = value");
    session.press("DEL");
    session.write("1\\n");
    assert_eq!(rows(&mut session), ["*[key = value]{value = key\\n}"]);
    session.press("RET");
    assert_eq!(session.text(), "value = key\n");
}

#[test]
fn without_a_match_the_first_prompt_stays() {
    let mut session = session("one");
    session.press("M-% x RET");
    assert_eq!(
        (bottom(&mut session), count(&mut session)),
        ("Replace: x".into(), "No match".into())
    );
}

#[test]
fn a_new_text_beyond_the_edge_stays_in_sight_at_the_current_match() {
    let text = format!("{} foo {} foo", "-".repeat(40), "-".repeat(4));
    let mut session = session(&text);
    session.press("M-% f o o RET");
    session.write("0123456789");
    for (cells, is_cut) in [(41..54, [false, true]), (47..60, [true, false])] {
        let row = screen(&mut session).rows[0].clone();
        let current = row.found.iter().find(|found| found.is_current).unwrap();
        assert_eq!((current.cells.clone(), row.fringe.is_cut), (cells, is_cut), "{row:?}");
        session.press("C-s");
    }
}

#[test]
fn a_change_of_the_file_keeps_the_matches() {
    let mut session = session("foo a foo b foo");
    session.press("C-x C-s");
    let format = session.calls.last().unwrap().id;
    session.press("M-% f o o RET x C-s");
    let change = Change::new(vec![Edit::new(4..5, "long"), Edit::new(12..14, "")]).unwrap();
    session.reply(format, Ok(Answer::Change(change)));
    assert_eq!(session.text(), "foo long foo b o");
    assert_eq!(rows(&mut session), ["[foo]{x} long *[foo]{x} b o"]);
}

#[test]
fn a_new_version_from_the_disk_brings_its_matches() {
    let mut session = session("foo a\nb\nfoo c\nfoo d\n");
    session.press("M-% f o o RET x M-k C-s");
    assert_eq!(count(&mut session), "2 of 2");
    let reload = |session: &mut Session, new: &str| {
        let effects = session.editor.hear(Event::DiskChanged { file: FileId(0), is_gone: false });
        session.take(effects);
        session.answer(Ok(Answer::Text(new.into())));
        assert_eq!(session.text(), new);
    };
    reload(&mut session, "foo a\nfoo b foo\nfoo c\nfoo d\n");
    let left = ["foo a", "[foo]{x} b [foo]{x}", "[foo]{x} c", "*[foo]{x} d"];
    assert_eq!(rows(&mut session)[..4], left);
    assert_eq!(count(&mut session), "4 of 4");
    reload(&mut session, "nothing\n");
    assert_eq!(count(&mut session), "No match");
    session.press("RET C-RET");
    assert_eq!((count(&mut session), session.text().as_str()), ("No match".into(), "nothing\n"));
    reload(&mut session, "a foo\n");
    session.press("RET");
    assert_eq!(session.text(), "a x\n");
    assert_eq!(session.editor.message(), "Replaced one match");
}

#[test]
fn a_replaced_match_does_not_come_back_after_a_change_of_the_file() {
    let mut session = session("foo\nfoo\nb\nfoo\n");
    session.press("C-x C-s");
    let format = session.calls.last().unwrap().id;
    session.press("M-% f o o RET f o o f o o RET M-k");
    // The change was made for the text before the replacement.
    let change = Change::new(vec![Edit::new(8..9, "foo b")]).unwrap();
    session.reply(format, Ok(Answer::Change(change)));
    let all = ["foofoo", "foo", "[foo]{foofoo} b", "*[foo]{foofoo}"];
    assert_eq!(rows(&mut session)[..4], all);
}

#[test]
fn a_match_that_is_left_out_stays_as_it_is() {
    let mut session = session("one one\none one");
    session.press("M-%");
    session.write("one");
    session.press("RET");
    session.write("two");
    session.press("C-s M-k");
    assert_eq!(rows(&mut session)[0], "[one]{two} one");
    assert_eq!((count(&mut session), cursor(&session)), ("2 of 3".into(), 8));
    session.press("C-RET");
    assert_eq!(session.text(), "two one\ntwo two");
    assert_eq!(session.editor.message(), "Replaced 3 matches");
    session.press("C-/ M-< M-%");
    session.write("one");
    session.press("RET M-k M-k M-k M-k");
    assert!(session.editor.prompt().is_none());
    assert_eq!(session.text(), "one one\none one");
}

#[test]
fn a_match_ends_with_the_selection() {
    let mut session = session("a b c d");
    session.press("C-SPC C-f C-f C-f M-% M-r");
    session.write("[a-z ]+");
    assert_eq!(count(&mut session), "1 of 1");
    session.press("RET");
    session.write("x");
    session.press("C-RET");
    assert_eq!(session.text(), "x c d");
}

#[test]
fn a_click_ends_the_replacement() {
    let mut session = session("one two one");
    session.press("M-% o n e RET x RET");
    session.editor.click(0, 3, false);
    assert_eq!((session.editor.prompt(), cursor(&session)), (None, 3));
}

#[test]
fn names_in_a_folder_change_too() {
    let mut session = listing();
    session.press("M-%");
    assert_eq!(session.editor.message(), "Press C-x C-q to edit the names first");
    session.press("C-x C-q M-%");
    let lines = lines(&mut session);
    session.write("rs");
    session.press("RET p y");
    let rows = screen(&mut session).rows;
    let row = rows.iter().find(|row| drawn(row).contains("a.*[rs]{py}")).unwrap();
    let old = lines.iter().find(|line| line.contains("a.rs")).unwrap();
    // The size and the date stay in their columns.
    assert_eq!(row.pieces.last().unwrap().cell, old.find("Sep").unwrap());
    session.press("C-RET");
    assert_eq!(names(&mut session), ["src", "a.py", "b9.py", "b10.py"]);
    session.press("C-/");
    assert_eq!(names(&mut session), ["src", "a.rs", "b9.rs", "b10.rs"]);
}

/// With a walk over all matches for each of them, this would take minutes.
#[test]
fn very_many_matches_are_replaced_at_once() {
    const COUNT: usize = 50_000;
    let old = "foo bar\n".repeat(COUNT);
    let mut session = session(&old);
    session.press("M-%");
    session.write("foo");
    session.press("RET");
    session.write("x");
    session.press("C-RET");
    assert_eq!(session.text(), "x bar\n".repeat(COUNT));
    session.press("C-/");
    assert_eq!(session.text(), old);
}
