#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

use text_editor_protocol::{Answer, Call, Event, Fault, FileId, Kind, Reply, Span};
use text_editor_window::{Editor, Effect, Part, Row, Screen};

const FILE: FileId = FileId(0);

fn editor(text: &str) -> Editor {
    let mut editor = Editor::default();
    let effects = editor.open("/a.rs");
    let [Effect::Send(request)] = effects.as_slice() else { panic!("{effects:?}") };
    let answer = Answer::Opened { file: FILE, path: "/a.rs".into(), text: text.to_owned() };
    editor.receive(Reply { id: request.id, result: Ok(answer) });
    editor.screen(9, 40);
    editor
}

/// Presses keys, and draws the window before each one as the program does.
fn press(editor: &mut Editor, keys: &str) -> Vec<Effect> {
    let press = |key: &str| {
        editor.screen(9, 40);
        editor.press(key.parse().unwrap())
    };
    keys.split(' ').flat_map(press).collect()
}

fn span(start: u32, end: u32, kind: Kind) -> Span {
    Span { start, end, kind }
}

fn colors(edits: u64, first: usize, removed: usize, lines: Vec<Vec<Span>>) -> Event {
    Event::Colors { file: FILE, edits, first, removed, lines }
}

fn colored(screen: &Screen, row: usize) -> Vec<(&str, Kind)> {
    let parts = screen.rows[row].parts.iter();
    parts.filter_map(|Part { text, kind, .. }| Some((text.as_str(), (*kind)?))).collect()
}

#[test]
fn colors_of_the_host_reach_their_cells() {
    let mut editor = editor("\tfn a");
    editor.hear(colors(0, 0, 0, vec![vec![span(1, 3, Kind::Keyword), span(4, 5, Kind::Function)]]));
    let screen = editor.screen(9, 40);
    assert_eq!(colored(&screen, 0), [("fn", Kind::Keyword), ("a", Kind::Function)]);
    let cells: Vec<_> = screen.rows[0].parts.iter().map(|part| part.cell).collect();
    assert_eq!(cells, [0, 4, 6, 7]);
}

#[test]
fn colors_move_with_a_change_before_the_host_answers() {
    let mut editor = editor("// a\nfn b");
    let lines = vec![vec![span(0, 4, Kind::Comment)], vec![span(0, 2, Kind::Keyword)]];
    editor.hear(colors(0, 0, 0, lines));
    press(&mut editor, "right right right x");
    assert_eq!(colored(&editor.screen(9, 40), 0), [("// xa", Kind::Comment)]);
    press(&mut editor, "C-e RET");
    let screen = editor.screen(9, 40);
    assert_eq!(colored(&screen, 1), []);
    assert_eq!(colored(&screen, 2), [("fn", Kind::Keyword)]);
    press(&mut editor, "DEL");
    assert_eq!(colored(&editor.screen(9, 40), 1), [("fn", Kind::Keyword)]);
}

#[test]
fn old_colors_wait_for_the_newest_ones() {
    let mut editor = editor("ab");
    press(&mut editor, "RET RET");
    editor.hear(colors(1, 0, 0, vec![vec![], vec![span(0, 2, Kind::Type)]]));
    assert_eq!(colored(&editor.screen(9, 40), 1), []);
    editor.hear(colors(2, 1, 0, vec![vec![]]));
    assert_eq!(colored(&editor.screen(9, 40), 2), [("ab", Kind::Type)]);
}

#[test]
fn a_fault_is_marked_and_explained_on_its_line() {
    let mut editor = editor("one\nlet a: u8 = \"\";");
    let fault = Fault { start: 16, end: 18, is_error: true, message: "expected u8".into() };
    press(&mut editor, "x");
    editor.hear(Event::Faults { file: FILE, index: 0, edits: 0, faults: vec![fault] });
    let screen = editor.screen(9, 40);
    let [mark] = screen.rows[1].faults.as_slice() else { panic!("not one mark") };
    assert_eq!((mark.cells.start, mark.cells.end, mark.is_error), (12, 14, true));
    assert_eq!(screen.bottom, "");
    assert_eq!(screen.mode.errors, 1);
    press(&mut editor, "down");
    assert_eq!(editor.screen(9, 40).bottom, "expected u8");
}

#[test]
fn the_lines_of_a_fault_are_divided() {
    let mut editor = editor("one");
    let message = "mismatched types\nexpected struct `A`\n\n  found:\n\ttype `()`.\nSee B";
    let faults = vec![Fault { start: 0, end: 3, is_error: true, message: message.into() }];
    editor.hear(Event::Faults { file: FILE, index: 0, edits: 0, faults });
    let shown = "mismatched types; expected struct `A`; found: type `()`. See B";
    assert_eq!(editor.screen(9, 90).bottom, shown);
}

#[test]
fn the_fault_under_the_cursor_is_shown_before_the_first_of_its_line() {
    let mut editor = editor("one two three\nfour");
    let fault = |start, end, message: &str| {
        let is_error = message != "warning";
        Fault { start, end, is_error, message: message.into() }
    };
    let long = "a\nb ".repeat(50);
    let mut faults = vec![fault(4, 7, "two"), fault(0, 13, "all"), fault(4, 7, "warning")];
    editor.hear(Event::Faults { file: FILE, index: 0, edits: 0, faults: faults.clone() });
    let mut shown = |keys: &str| {
        press(&mut editor, keys);
        editor.screen(9, 40).bottom
    };
    assert_eq!(shown("right"), "all (+2 more)");
    assert_eq!(shown("M-g n"), "two (+2 more)");
    assert_eq!(shown("C-e"), "all (+2 more)");
    assert_eq!(shown("down"), "");
    faults[1] = fault(8, 13, "three");
    faults[2] = fault(9, 9, &long);
    editor.hear(Event::Faults { file: FILE, index: 0, edits: 0, faults });
    let mut shown = |keys: &str| {
        press(&mut editor, keys);
        editor.screen(9, 40).bottom
    };
    // Between the ranges, the first one of the line is shown.
    assert_eq!(shown("up C-a"), "two (+2 more)");
    assert_eq!(shown("C-e"), "three (+2 more)");
    let bottom = shown("C-a C-right C-right right right");
    assert_eq!(bottom.chars().count(), 80);
    assert!(
        bottom.starts_with("a; b a; b a") && bottom.ends_with("\u{2026} (+2 more)"),
        "{bottom}"
    );
}

#[test]
fn the_next_fault_can_be_visited() {
    let mut editor = editor("one\ntwo\nthree");
    let fault = |start| Fault { start, end: start + 1, is_error: true, message: start.to_string() };
    editor.hear(Event::Faults { file: FILE, index: 0, edits: 0, faults: vec![fault(8), fault(4)] });
    let places = [4, 8, 4].map(|_| {
        press(&mut editor, "M-g n");
        editor.document().selections().primary().head
    });
    assert_eq!(places, [4, 8, 4]);
    assert_eq!(editor.screen(9, 40).bottom, "4");
}

#[test]
fn an_error_of_two_servers_is_shown_once() {
    let mut editor = editor("one\ntwo\n");
    let fault = |start: usize, is_error, message: &str| {
        let message = message.to_owned();
        Fault { start, end: start + 3, is_error, message }
    };
    let tell = |editor: &mut Editor, index, edits, faults| {
        editor.hear(Event::Faults { file: FILE, index, edits, faults });
        let screen = editor.screen(9, 40);
        let marks = screen.rows.iter().map(|row| row.faults.len()).sum::<usize>();
        (marks, screen.mode.errors, screen.bottom)
    };
    let both = vec![fault(0, true, "not in ruff"), fault(0, true, "unknown")];
    assert_eq!(tell(&mut editor, 1, 0, both), (2, 2, "not in ruff (+1 more)".into()));
    let types = vec![fault(0, true, "no type")];
    assert_eq!(tell(&mut editor, 0, 0, types), (1, 1, "no type".into()));
    let rules = vec![fault(0, true, "unknown"), fault(4, false, "unused")];
    assert_eq!(tell(&mut editor, 1, 0, rules.clone()), (2, 1, "no type".into()));
    press(&mut editor, "x DEL");
    assert_eq!(tell(&mut editor, 0, 2, Vec::new()), (2, 1, "unknown".into()));
    let hint = vec![fault(0, false, "maybe unknown")];
    assert_eq!(tell(&mut editor, 0, 2, hint), (2, 1, "unknown".into()));
}

fn asks_for(programs: &[&str]) -> Event {
    let programs = programs.iter().map(|program| (*program).into()).collect();
    Event::Asks { plugin: "rust".into(), name: "Rust".into(), programs }
}

fn asks() -> Event {
    asks_for(&["rust-analyzer"])
}

#[test]
fn a_plugin_runs_a_program_only_after_a_yes() {
    let mut editor = editor("");
    editor.hear(asks());
    editor.hear(asks());
    let question = "Allow the Rust plugin to run rust-analyzer? C-c y for yes, C-c n for no";
    assert_eq!(editor.screen(9, 80).bottom, question);
    let effects = press(&mut editor, "C-c y");
    let [Effect::Send(request)] = effects.as_slice() else { panic!("{effects:?}") };
    assert_eq!(
        request.call,
        Call::Allow { plugin: "rust".into(), programs: vec!["rust-analyzer".into()] }
    );
    assert_eq!(press(&mut editor, "C-c y"), []);
    press(&mut editor, "x");
    editor.hear(asks());
    assert_eq!(press(&mut editor, "C-c n"), []);
    assert_eq!(editor.message(), "The Rust plugin is not allowed to run rust-analyzer");
}

/// Returns the lines of the minibuffer, with the rows above it.
fn minibuffer(editor: &mut Editor, rows: usize, cells: usize) -> Vec<String> {
    editor.set_size(rows, cells);
    let screen = editor.screen(rows, cells);
    screen.guide.iter().map(Row::text).chain([screen.bottom]).collect()
}

#[test]
fn the_keys_of_a_long_question_have_their_own_line() {
    let mut editor = editor("a\nb\nc\nd\ne\nf\ng\nh");
    editor.hear(asks());
    let whole = "Allow the Rust plugin to run rust-analyzer? C-c y for yes, C-c n for no";
    let keys = "C-c y for yes, C-c n for no";
    assert_eq!(minibuffer(&mut editor, 12, whole.len()), [whole]);
    let question = "Allow the Rust plugin to run rust-analyzer?";
    assert_eq!(minibuffer(&mut editor, 12, whole.len() - 1), [question, keys]);
    let lines = ["Allow the Rust plugin to run", "rust-analyzer?", keys];
    assert_eq!(minibuffer(&mut editor, 12, 30), lines);
    assert_eq!(minibuffer(&mut editor, 3, 30), [whole]);

    // The file stays in place behind the new rows, and gets them back after the answer.
    let text = |screen: &Screen| screen.rows.iter().map(Row::text).collect::<Vec<_>>();
    let asking = text(&editor.screen(12, 30));
    press(&mut editor, "C-c n");
    press(&mut editor, "C-g");
    let after = editor.screen(12, 30);
    assert_eq!(after.guide.len(), 0);
    assert_eq!(asking[..], text(&after)[..asking.len()]);
}

#[test]
fn a_question_that_is_longer_than_its_rows_ends_with_an_ellipsis() {
    let mut editor = editor("");
    editor.hear(asks_for(&["one", "two", "three", "four", "five", "six", "seven", "eight"]));
    let lines = minibuffer(&mut editor, 9, 30);
    let expected = [
        "Allow the Rust plugin to run",
        "one, two, three, four, five, \u{2026}",
        "C-c y for yes, C-c n for no",
    ];
    assert_eq!(lines, expected);
}

#[test]
fn one_yes_covers_all_programs_of_a_plugin() {
    let mut editor = editor("");
    editor.hear(asks_for(&["a", "b c", "d"]));
    let question = "Allow the Rust plugin to run a, b c and d? C-c y for yes, C-c n for no";
    assert_eq!(editor.screen(9, 80).bottom, question);
    let effects = press(&mut editor, "C-c y");
    let [Effect::Send(request)] = effects.as_slice() else { panic!("{effects:?}") };
    let programs = ["a", "b c", "d"].map(str::to_owned).to_vec();
    assert_eq!(request.call, Call::Allow { plugin: "rust".into(), programs });
    editor.hear(asks_for(&["a", "b"]));
    press(&mut editor, "C-c n");
    assert_eq!(editor.message(), "The Rust plugin is not allowed to run a or b");
}

#[test]
fn a_no_holds_until_the_program_ends() {
    let mut editor = editor("");
    editor.hear(asks());
    press(&mut editor, "C-c n x");
    editor.hear(asks());
    assert_eq!(editor.screen(9, 80).bottom, "");
    editor.hear(asks_for(&["other"]));
    assert!(editor.screen(9, 80).bottom.starts_with("Allow the Rust plugin to run other?"));
}

#[test]
fn a_typed_letter_never_answers_a_plugin() {
    let mut editor = editor("");
    editor.hear(asks());
    for request in press(&mut editor, "y n RET y") {
        let Effect::Send(request) = request else { continue };
        assert!(!matches!(request.call, Call::Allow { .. }));
    }
    assert_eq!(editor.document().text().to_string(), "yn\ny");
    assert!(editor.screen(9, 80).bottom.starts_with("Allow the Rust plugin to run"));
}
