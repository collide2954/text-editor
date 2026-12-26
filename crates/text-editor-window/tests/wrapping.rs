//! Tests of the wrapped lines of prose. The model is `visual-line-mode` of Emacs.
#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod session;

use proptest::prelude::*;
use session::listing::listing;
use session::{Session, line};
use text_editor_protocol::{
    Answer, Call, Difference, Entry, Event, Fault, FileId, Kind, Language, Span,
};
use text_editor_text::{Change, Edit};
use text_editor_window::{Effect, Novelty, Row, Screen};

const FILE: FileId = FileId(0);
/// The size of the text area. One cell of each row is free.
const SIZE: (usize, usize) = (10, 21);

/// Two paragraphs. The rows of the first one are `one two three four `, `five six seven eight` and
/// `nine ten`.
const TEXT: &str = "one two three four five six seven eight nine ten\n\nelf";

fn open(path: &str, text: &str) -> Session {
    let mut session = Session::new();
    session.open(FILE, path, text);
    session.editor.set_size(SIZE.0, SIZE.1);
    draw(&mut session);
    session
}

fn prose(text: &str) -> Session {
    open("/notes.md", text)
}

fn draw(session: &mut Session) -> Screen {
    session.editor.screen(SIZE.0, SIZE.1)
}

/// Presses the keys, and draws the window after each one.
fn press(session: &mut Session, keys: &str) {
    for key in keys.split(' ') {
        session.press(key);
        draw(session);
    }
}

fn run(session: &mut Session, command: &str) {
    session.press("M-x");
    session.write(command);
    press(session, "RET");
}

/// Returns the text of each row, without the spaces at its end.
fn texts(session: &mut Session) -> Vec<String> {
    draw(session).rows.iter().map(|row| line(row).trim_end().to_owned()).collect()
}

fn head(session: &Session) -> usize {
    session.editor.document().selections().cursor()
}

/// Returns the row and the cell of each cursor on the screen.
fn cursors(session: &mut Session) -> Vec<(usize, usize)> {
    let rows = draw(session).rows.into_iter().enumerate();
    rows.flat_map(|(at, row)| row.cursors.into_iter().map(move |cell| (at, cell))).collect()
}

/// Presses the keys, and returns the place of the cursor after each one.
fn way(session: &mut Session, keys: &str) -> Vec<(usize, usize)> {
    let step = |key| {
        session.press(key);
        cursors(session)[0]
    };
    keys.split(' ').map(step).collect()
}

/// Returns something of each row that has it, with the index of the row.
fn marks<T>(session: &mut Session, mark: impl Fn(&Row) -> Vec<T>) -> Vec<(usize, T)> {
    let rows = draw(session).rows;
    let rows = rows.iter().enumerate();
    rows.flat_map(|(at, row)| mark(row).into_iter().map(move |own| (at, own))).collect()
}

#[test]
fn prose_is_wrapped_and_code_is_not() {
    let mut session = prose(TEXT);
    let rows = ["one two three four", "five six seven eight", "nine ten", "", "elf"];
    assert_eq!(texts(&mut session), rows);
    let screen = draw(&mut session);
    let numbers: Vec<_> = screen.rows.iter().map(|row| (row.line, row.start)).collect();
    assert_eq!(numbers, [(1, 0), (1, 19), (1, 40), (2, 0), (3, 0)]);
    assert!(screen.rows.iter().all(|row| row.fringe.is_cut == [false; 2]));
    assert_eq!(screen.mode.to_string(), "U:---  notes.md  All  (1,1)  (Text Wrap)");
    assert_eq!((session.text().as_str(), session.editor.is_modified()), (TEXT, false));

    let mut session = open("/a.rs", TEXT);
    assert_eq!(texts(&mut session), ["one two three four fi", "", "elf"]);
    let screen = draw(&mut session);
    assert_eq!(screen.rows[0].fringe.is_cut, [false, true]);
    assert_eq!(screen.mode.to_string(), "U:---  a.rs  All  (1,1)  (Text)");
}

#[test]
fn a_command_switches_the_wrapping_of_one_buffer() {
    let mut session = open("/a.rs", TEXT);
    run(&mut session, "wrap-lines");
    assert_eq!(texts(&mut session).len(), 5);
    assert_eq!(session.editor.message(), "The long lines of a.rs are wrapped");
    // The name in Emacs works too, and another file keeps its own way.
    session.open(FileId(1), "/notes.txt", TEXT);
    run(&mut session, "visual-line-mode");
    assert_eq!(texts(&mut session).len(), 3);
    assert_eq!(session.editor.message(), "The long lines of notes.txt scroll to the side");
    session.open(FILE, "/a.rs", TEXT);
    assert_eq!(texts(&mut session).len(), 5);
}

#[test]
fn the_cursor_stays_visible_when_the_wrapping_changes() {
    let mut session = prose(TEXT);
    press(&mut session, "C-n C-n C-e");
    assert_eq!(cursors(&mut session), [(2, 8)]);
    run(&mut session, "wrap-lines");
    assert_eq!((head(&session), cursors(&mut session)), (48, vec![(0, 20)]));
    run(&mut session, "wrap-lines");
    assert_eq!((head(&session), cursors(&mut session)), (48, vec![(2, 8)]));
    // A movement up starts from the present cell and not from the old column.
    assert_eq!(way(&mut session, "C-p"), [(1, 8)]);
}

#[test]
fn a_listing_is_never_wrapped() {
    let mut session = listing();
    run(&mut session, "wrap-lines");
    assert_eq!(session.editor.message(), "The lines of work cannot be wrapped");
}

#[test]
fn the_cursor_moves_by_rows() {
    let mut session = prose(TEXT);
    // The cell stays the same over a short row, and the cursor goes from row to row.
    assert_eq!(
        way(&mut session, "M-f M-f C-n C-n C-n C-n"),
        [(0, 3), (0, 7), (1, 7), (2, 7), (3, 0), (4, 3)]
    );
    assert_eq!(way(&mut session, "C-p C-p C-p C-p C-p"), [(3, 0), (2, 7), (1, 7), (0, 7), (0, 0)]);
    press(&mut session, "M->");
    assert_eq!(way(&mut session, "C-n C-b C-n"), [(4, 3), (4, 2), (4, 3)]);
    // C-f goes on in the next row.
    session = prose(TEXT);
    press(&mut session, "C-e");
    assert_eq!(way(&mut session, "C-f C-b"), [(1, 0), (0, 18)]);
}

#[test]
fn the_ends_of_a_line_are_those_of_the_row() {
    let mut session = prose(TEXT);
    assert_eq!(way(&mut session, "C-e C-e C-a"), [(0, 18), (0, 18), (0, 0)]);
    assert_eq!(way(&mut session, "C-n C-f C-a C-a C-e"), [(1, 0), (1, 1), (1, 0), (1, 0), (1, 20)]);
    assert_eq!(way(&mut session, "C-n C-e C-a"), [(2, 8), (2, 8), (2, 0)]);
    // In the first row, C-a still goes to the first letter first.
    let mut session = prose("  one two three four five six");
    assert_eq!(way(&mut session, "C-e C-a C-a"), [(0, 20), (0, 2), (0, 0)]);
}

#[test]
fn a_cut_to_the_end_ends_with_the_row() {
    let mut session = prose(TEXT);
    press(&mut session, "M-f C-k");
    assert_eq!(session.text(), "onefive six seven eight nine ten\n\nelf");
    assert_eq!(session.effects, [Effect::Copy(" two three four ".into())]);
    press(&mut session, "C-k C-k C-k");
    assert_eq!(session.text(), "one\nelf");
}

#[test]
fn a_long_word_is_split_and_a_wide_letter_is_not() {
    let mut session = prose(&format!("a {}\n{}", "b".repeat(30), "\u{65e5}".repeat(11)));
    let rows = ["a", &"b".repeat(20), &"b".repeat(10), &"\u{65e5}".repeat(10), "\u{65e5}"];
    assert_eq!(texts(&mut session), rows);
    // The end of a full row is before its last letter, because the next position is in the next row.
    assert_eq!(way(&mut session, "C-n C-e C-n"), [(1, 0), (1, 19), (2, 10)]);
}

#[test]
fn a_page_and_the_wheel_go_by_rows() {
    // Each paragraph has two rows.
    let text = vec!["one two three four five six"; 30].join("\n");
    let mut session = prose(&text);
    press(&mut session, "C-n C-n C-n C-v");
    let screen = draw(&mut session);
    assert_eq!((screen.top, screen.rows[0].line, screen.rows[0].start), (8, 5, 0));
    assert_eq!(cursors(&mut session), [(3, 0)]);
    press(&mut session, "M-v");
    assert_eq!((draw(&mut session).top, cursors(&mut session)), (0, vec![(3, 0)]));
    session.editor.scroll(3);
    let screen = draw(&mut session);
    assert_eq!((screen.top, screen.rows[0].line, screen.rows[0].start), (3, 2, 19));
    assert_eq!(screen.mode.part, "5%");
    press(&mut session, "M->");
    let screen = draw(&mut session);
    assert_eq!((screen.top, screen.mode.part.as_str()), (50, "Bot"));
}

#[test]
fn a_paragraph_that_fills_the_window_scrolls_row_by_row() {
    let mut session = prose(&"one two three four ".repeat(40));
    press(&mut session, &["C-n"; 12].join(" "));
    let screen = draw(&mut session);
    assert_eq!((screen.top, cursors(&mut session)), (3, vec![(9, 0)]));
    assert_eq!(screen.rows.iter().filter(|row| row.is_current).count(), 1);
    assert!(screen.rows[9].is_current);
    press(&mut session, "C-v");
    assert_eq!((draw(&mut session).top, cursors(&mut session)), (11, vec![(9, 0)]));
}

#[test]
fn the_mouse_finds_the_letters_of_each_row() {
    let mut session = prose(TEXT);
    let effects = session.editor.click(1, 5, false);
    session.take(effects);
    assert_eq!((head(&session), cursors(&mut session)), (24, vec![(1, 5)]));
    // A place after the end of a row belongs to this row.
    session.editor.click(0, 20, false);
    assert_eq!(cursors(&mut session), [(0, 18)]);
    session.editor.click(2, 20, false);
    assert_eq!(cursors(&mut session), [(2, 8)]);
    // A drag over two rows selects the end of one and the start of the other.
    session.editor.click(0, 14, false);
    session.editor.click(1, 4, true);
    let selected = marks(&mut session, |row| row.selected.clone());
    assert_eq!(selected, [(0, 14..19), (1, 0..4)]);
    assert_eq!(session.editor.release(), [Effect::OfferSelection("four five".into())]);
}

#[test]
fn a_match_and_a_label_are_in_their_row() {
    let mut session = prose(TEXT);
    session.press("C-s");
    session.write("four five");
    let found = marks(&mut session, |row| row.found.iter().map(|own| own.cells.clone()).collect());
    assert_eq!(found, [(0, 14..19), (1, 0..4)]);
    press(&mut session, "C-g C-'");
    session.write("en");
    // The letters are in `seven` and in `ten`.
    let labels = marks(&mut session, |row| row.labels.iter().map(|own| own.cell).collect());
    assert_eq!(labels, [(1, 12), (2, 6)]);
}

#[test]
fn a_cursor_can_be_added_in_the_next_row() {
    let mut session = prose(TEXT);
    press(&mut session, "C-f C-S-down C-S-down");
    assert_eq!(cursors(&mut session), [(0, 1), (1, 1), (2, 1)]);
    press(&mut session, "x");
    assert_eq!(session.text(), "oxne two three four fxive six seven eight nxine ten\n\nelf");
    press(&mut session, "C-e");
    assert_eq!(cursors(&mut session), [(0, 19), (1, 15), (2, 15)]);
}

#[test]
fn colors_faults_and_brackets_go_over_the_edge() {
    let mut session = prose("one two three (four five) #ff0000 a");
    let fault = Fault { start: 15, end: 24, is_error: true, message: "wrong".into() };
    session.editor.hear(Event::Faults { file: FILE, index: 0, edits: 0, faults: vec![fault] });
    let spans = vec![vec![Span { start: 15, end: 24, kind: Kind::Text }]];
    session.editor.hear(Event::Colors { file: FILE, edits: 0, first: 0, removed: 0, lines: spans });
    let rows = ["one two three (four", "five) #ff0000 a"];
    assert_eq!(texts(&mut session), rows);
    let faults =
        marks(&mut session, |row| row.faults.iter().map(|own| own.cells.clone()).collect());
    assert_eq!(faults, [(0, 15..20), (1, 0..4)]);
    // The mark in the margin is where the fault starts.
    let errors = marks(&mut session, |row| row.fringe.has_error.into_iter().collect());
    assert_eq!(errors, [(0, true)]);
    let colored = marks(&mut session, |row| {
        let parts = row.parts.iter().filter(|part| part.kind.is_some());
        parts.map(|part| (part.cell, part.text.clone())).collect()
    });
    assert_eq!(colored, [(0, (15, "four ".into())), (1, (0, "five".into()))]);
    let swatches =
        marks(&mut session, |row| row.swatches.iter().map(|own| own.cells.clone()).collect());
    assert_eq!(swatches, [(1, 6..13)]);
    session.editor.click(0, 14, false);
    let brackets = marks(&mut session, |row| row.brackets.clone());
    assert_eq!(brackets, [(0, 14..15), (1, 4..5)]);
}

#[test]
fn a_changed_line_has_its_mark_in_each_row() {
    let mut session = prose(TEXT);
    let changed = |lines, removed| Difference { lines, removed };
    let differences = vec![changed(0..1, 1), changed(3..3, 1)];
    session.editor.hear(Event::Differences { file: FILE, edits: 0, differences });
    let screen = draw(&mut session);
    let novelties: Vec<_> = screen.rows.iter().map(|row| row.fringe.novelty).collect();
    assert_eq!(novelties[..3], [Some(Novelty::Changed); 3]);
    assert_eq!(novelties[3..], [None, None]);
    let deleted: Vec<_> = screen.rows.iter().map(|row| row.fringe.is_before_deleted).collect();
    assert_eq!(deleted, [false, false, false, false, true]);
}

#[test]
fn the_completion_list_is_below_the_row_of_the_cursor() {
    let mut session = prose("one two three four ");
    press(&mut session, "M->");
    press(&mut session, "p");
    let call = session.last(|call| matches!(call, Call::Complete { .. }));
    let entry = Entry {
        label: "print".into(),
        detail: String::new(),
        filter: "print".into(),
        range: 19..20,
        text: "print".into(),
        stops: Vec::new(),
    };
    session.reply(call, Ok(Answer::Entries { list: 7, entries: vec![entry] }));
    // The word does not fit into the first row.
    session.write("ri");
    let screen = draw(&mut session);
    assert_eq!(screen.rows[1].cursors, [3]);
    let list = screen.list.unwrap();
    assert_eq!((list.row, list.cell), (2, 0));
}

#[test]
fn a_new_width_keeps_the_row_of_the_cursor() {
    let text = vec!["one two three four five six"; 30].join("\n");
    let mut session = prose(&text);
    press(&mut session, "M-g g");
    session.write("20:20");
    press(&mut session, "RET");
    let (row, _) = cursors(&mut session)[0];
    let screen = session.editor.screen(SIZE.0, 12);
    let new = screen.rows.iter().position(|row| !row.cursors.is_empty());
    assert_eq!((new, screen.rows[row].line), (Some(row), 20));
}

#[test]
fn a_change_from_outside_keeps_the_rows_on_the_screen() {
    let text = vec!["one two three four five six"; 30].join("\n");
    let mut session = prose(&text);
    press(&mut session, "C-x C-s");
    session.editor.scroll(21);
    let old = draw(&mut session).rows[0].clone();
    assert_eq!((old.line, old.start), (11, 19));
    let above = "a new line with more than one row at the top\n";
    let change = Change::new(vec![Edit::new(0..0, above)]).unwrap();
    let call = session.last(|call| matches!(call, Call::Format { .. }));
    session.reply(call, Ok(Answer::Change(change)));
    let new = draw(&mut session).rows[0].clone();
    assert_eq!((new.line, new.start), (12, 19));
}

#[test]
fn the_plugin_of_a_language_tells_whether_it_is_prose() {
    let tell = |session: &mut Session, is_prose: Option<bool>| {
        let language = |is_prose| Language { name: "A".into(), is_prose, ..Language::default() };
        let language = is_prose.map(language);
        session.editor.hear(Event::Language { file: FILE, language });
        texts(session).len()
    };
    let mut session = open("/paper.qmd", TEXT);
    assert_eq!(texts(&mut session).len(), 3);
    assert_eq!([Some(true), Some(false), None].map(|own| tell(&mut session, own)), [5, 3, 3]);
    // Without a plugin, the name decides.
    let mut session = open("/CMakeLists.txt", TEXT);
    assert_eq!([Some(false), None, Some(true)].map(|own| tell(&mut session, own)), [3, 5, 5]);
    // The choice of the user stays.
    run(&mut session, "wrap-lines");
    assert_eq!([Some(true), None].map(|own| tell(&mut session, own)), [3, 3]);
}

#[test]
fn a_file_that_gets_a_name_for_prose_is_wrapped() {
    let mut session = Session::new();
    session.editor.set_size(SIZE.0, SIZE.1);
    let effects = session.editor.paste(TEXT);
    session.take(effects);
    assert_eq!(texts(&mut session).len(), 3);
    session.press("C-x C-s");
    session.write("/notes.txt");
    session.press("RET");
    let path = "/notes.txt".to_owned();
    session.answer(Ok(Answer::Opened { file: FILE, path, text: TEXT.into() }));
    assert_eq!(texts(&mut session).len(), 5);
}

#[derive(Clone, Debug)]
enum Step {
    Key(&'static str),
    Width(usize),
    Scroll(isize),
    Click(usize, usize, bool),
}

fn step() -> impl Strategy<Value = Step> {
    let keys = prop::sample::select(vec![
        "a", "b", "SPC", "RET", "DEL", "C-d", "C-p", "C-n", "C-p", "C-n", "C-v", "M-v", "C-a",
        "C-e", "M-<", "M->", "C-SPC", "C-w", "C-k", "C-/", "C-S-z", "C-S-down", "C-S-up", "M-f",
        "M-b", "C-g",
    ]);
    prop_oneof![
        9 => keys.prop_map(Step::Key),
        1 => (2..30_usize).prop_map(Step::Width),
        1 => (-9..9_isize).prop_map(Step::Scroll),
        2 => (0..9_usize, 0..30_usize, any::<bool>())
            .prop_map(|(row, cell, extend)| Step::Click(row, cell, extend)),
    ]
}

/// The rows of a file have its whole text, and no letter is outside the window.
fn check(session: &mut Session, (rows, cells): (usize, usize), is_key: bool) {
    let screen = session.editor.screen(rows, cells);
    let document = session.editor.document();
    let text = document.text();
    for (row, next) in screen.rows.iter().zip(screen.rows.iter().skip(1)) {
        let place = (next.line, next.start);
        assert_eq!(place, row.next.map_or((row.line + 1, 0), |start| (row.line, start)));
    }
    for row in &screen.rows {
        let first = text.line_start(row.line - 1);
        let end = row.next.map_or(text.line_end(row.line - 1), |next| first + next);
        let own = text.slice(first + row.start..end);
        let shown = row.text();
        assert!(own.starts_with(&shown) && own[shown.len()..].trim_end_matches(' ').is_empty());
        let width =
            own.trim_end_matches(' ').chars().map(|own| if own > '\u{2000}' { 2 } else { 1 });
        assert!(width.sum::<usize>() < cells.max(3), "{own:?} in {cells}");
        assert!(row.cursors.iter().all(|cell| *cell < cells));
    }
    let shown = screen.rows.iter().filter(|row| row.is_current).count();
    assert!(shown <= 1 && (shown == 1 || !is_key), "the cursor is in one row: {screen:?}");
}

proptest! {
    #[test]
    fn the_rows_have_the_whole_text(
        text in "([a-c]{1,9}| |  |\u{65e5}\u{672c}|\n){0,90}",
        steps in prop::collection::vec(step(), 1..40),
    ) {
        let mut session = prose(&text);
        let mut size = (SIZE.0, SIZE.1);
        for step in steps {
            let is_key = matches!(step, Step::Key(_));
            match step {
                Step::Key(key) => session.press(key),
                Step::Width(width) => size.1 = width,
                Step::Scroll(rows) => session.editor.scroll(rows),
                Step::Click(row, cell, extend) => {
                    session.editor.click(row, cell, extend);
                }
            }
            check(&mut session, size, is_key);
        }
    }
}
