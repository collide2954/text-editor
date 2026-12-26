#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod session;

use session::Session;
use text_editor_protocol::{
    Answer, Call, Event, FileId, Grid, Hue, Problem, Request, Run, Scrollback, TerminalId,
};
use text_editor_window::{DocumentationPane, Effect, Found, Screen};

const TERMINAL: TerminalId = TerminalId(0);
const ROWS: usize = 20;
const CELLS: usize = 40;

fn grid(lines: &[&str]) -> Grid {
    let run = |line: &&str| Run {
        cell: 0,
        text: (*line).to_owned(),
        width: line.len().try_into().unwrap(),
        fore: Hue::Text,
        back: Hue::Page,
        is_bold: false,
    };
    let rows = lines.iter().map(|line| vec![run(line)]).collect();
    Grid { rows, scrollback: Scrollback::HasLines, ..Grid::default() }
}

fn show(session: &mut Session, grid: Grid) {
    session.editor.hear(Event::Terminal { terminal: TERMINAL, grid });
}

/// An open file above a shell with the keyboard focus. The pane has 8 rows.
fn with_shell() -> Session {
    let mut session = Session::with("one\ntwo\nthree\n");
    session.editor.set_size(ROWS, CELLS);
    session.press("C-x t");
    session.answer(Ok(Answer::Terminal { terminal: TERMINAL }));
    show(&mut session, grid(&["$ live"]));
    session.calls.clear();
    session
}

/// A shell whose output is open as text, with the keyboard focus.
fn reading(text: &str) -> Session {
    let mut session = with_shell();
    session.press("C-x C-j");
    session.answer(Ok(Answer::Text(text.into())));
    session.calls.clear();
    session
}

fn numbers(last: usize) -> String {
    (1..=last).map(|number| number.to_string()).collect::<Vec<_>>().join("\n")
}

fn screen(session: &mut Session) -> Screen {
    session.editor.screen(ROWS, CELLS)
}

fn pane(session: &mut Session) -> DocumentationPane {
    screen(session).documentation.unwrap()
}

fn lines(session: &mut Session) -> Vec<String> {
    pane(session).lines()
}

fn wheel(session: &mut Session, lines: isize) {
    let effects = session.editor.scroll_pane(lines);
    session.take(effects);
}

/// Presses and releases the mouse button at a row and a cell of the pane.
fn click(session: &mut Session, row: usize, cell: usize) {
    session.take_click(row, cell);
    let effects = session.editor.release();
    session.take(effects);
}

fn calls(session: &Session) -> Vec<Call> {
    session.calls.iter().map(|request| request.call.clone()).collect()
}

/// Whether the pane shows the screen of the shell with the keyboard focus.
fn is_live(session: &mut Session) -> bool {
    let screen = screen(session);
    screen.documentation.is_none() && screen.terminal.is_some_and(|pane| pane.is_active)
}

const REQUEST: Call = Call::Scrollback { terminal: TERMINAL };

fn locate(path: &str) -> Call {
    Call::Locate { terminal: TERMINAL, path: path.into() }
}

#[test]
fn the_output_opens_as_text_and_the_same_key_returns_to_the_shell() {
    let mut session = with_shell();
    session.press("C-x C-j");
    assert_eq!(calls(&session), [REQUEST]);
    assert!(is_live(&mut session));
    session.answer(Ok(Answer::Text("one\n$ two".into())));
    let shown = screen(&mut session);
    assert!(shown.terminal.is_none() && shown.wants_key);
    let text = shown.documentation.unwrap();
    assert_eq!(text.lines(), ["one", "$ two"]);
    assert_eq!(text.mode.to_string(), "U:%%-  *terminal*  All  (2,6)  (Terminal text)");
    assert_eq!((text.rows[1].cursors.as_slice(), text.mode.is_active), ([5].as_slice(), true));
    assert_eq!(text.key_help, "q returns to the shell");

    session.press("C-p C-a");
    show(&mut session, grid(&["$ later"]));
    let text = pane(&mut session);
    assert_eq!(
        (text.lines()[1].as_str(), text.rows[0].cursors.as_slice()),
        ("$ two", [0].as_slice())
    );
    session.press("C-x C-j");
    assert!(is_live(&mut session));
    assert_eq!(calls(&session), [REQUEST]);
    session.press("l C-x C-j");
    let typed = Call::Type { terminal: TERMINAL, bytes: "l".into() };
    assert_eq!(calls(&session)[1..], [typed, REQUEST]);
    session.answer(Ok(Answer::Text("$ later".into())));
    assert_eq!(lines(&mut session), ["$ later"]);
    session.press("q");
    assert!(is_live(&mut session));
}

#[test]
fn keys_do_not_reach_the_program_while_the_output_is_open() {
    let mut session = with_shell();
    session.press("C-x C-j a C-w RET C-n");
    assert_eq!(session.editor.message(), "");
    session.press("C-g C-SPC M->");
    session.answer(Ok(Answer::Text("text".into())));
    session.press("a C-w");
    let message = "Press q to return to the shell, or C-x o to switch to the file";
    assert_eq!(session.editor.message(), message);
    let effects = session.editor.paste("text");
    session.take(effects);
    assert_eq!(session.editor.message(), message);
    assert_eq!((calls(&session), session.text().as_str()), (vec![REQUEST], "one\ntwo\nthree\n"));
    assert_eq!(session.editor.document().selections().primary().head, 0);
    session.press("C-x o x");
    assert_eq!(session.text(), "xone\ntwo\nthree\n");
    assert_eq!(lines(&mut session), ["text"]);
    session.press("C-x o C-x t");
    assert!(is_live(&mut session));
}

#[test]
fn a_wrapped_line_of_the_output_is_copied_whole() {
    let line = "0123456789".repeat(9);
    let mut session = reading(&format!("$ x\n{line}\n$"));
    let rows = lines(&mut session);
    assert_eq!(rows, ["$ x", &line[..40], &line[..40], &line[..10], "$"]);
    session.press("C-p C-a M-w");
    assert_eq!(session.effects, [Effect::Copy(format!("{line}\n"))]);
    // The cursor after a full row is still in the pane.
    session.press("C-p C-e");
    assert_eq!(pane(&mut session).rows[2].cursors, [39]);
    assert_eq!(pane(&mut session).mode.place, Some((2, 81)));
}

#[test]
fn the_wheel_opens_the_output_and_returns_after_its_end() {
    let mut session = with_shell();
    session.press("C-x o");
    session.calls.clear();
    wheel(&mut session, 3);
    assert_eq!(calls(&session), []);
    wheel(&mut session, -3);
    wheel(&mut session, -2);
    assert_eq!(calls(&session), [REQUEST]);
    session.answer(Ok(Answer::Text(numbers(50))));
    let text = pane(&mut session);
    assert_eq!((text.lines()[0].as_str(), text.mode.is_active), ("38", false));
    assert!(screen(&mut session).mode.is_active);
    wheel(&mut session, -99);
    assert_eq!(lines(&mut session)[0], "1");
    wheel(&mut session, 99);
    assert_eq!(lines(&mut session)[0], "43");
    wheel(&mut session, 1);
    let live = screen(&mut session);
    assert!(live.documentation.is_none() && live.mode.is_active);
    // The keys were in the shell, and stay there.
    session.press("C-x o");
    session.calls.clear();
    wheel(&mut session, -1);
    session.answer(Ok(Answer::Text(numbers(50))));
    assert!(pane(&mut session).mode.is_active);
    wheel(&mut session, 1);
    wheel(&mut session, 1);
    assert!(is_live(&mut session));
}

#[test]
fn the_wheel_can_return_before_the_output_is_there() {
    let mut session = with_shell();
    wheel(&mut session, -1);
    wheel(&mut session, 2);
    let request = session.calls[0].id;
    session.reply(request, Ok(Answer::Text(numbers(50))));
    assert!(is_live(&mut session));
    session.press("C-x C-j C-x C-j C-x C-j");
    let [_, first, second] = session.calls.as_slice() else { panic!("{:?}", session.calls) };
    let (first, second) = (first.id, second.id);
    session.reply(first, Ok(Answer::Text(numbers(50))));
    session.press("C-p");
    session.reply(second, Ok(Answer::Text(numbers(51))));
    assert_eq!(pane(&mut session).mode.place, Some((49, 3)));
}

#[test]
fn the_wheel_leaves_a_screen_without_scrollback_alone() {
    for scrollback in [Scrollback::Empty, Scrollback::AlternateScreen] {
        let mut session = with_shell();
        show(&mut session, Grid { scrollback, ..grid(&["a"]) });
        wheel(&mut session, -3);
        assert_eq!(calls(&session), []);
        // The key works there too.
        session.press("C-x C-j");
        assert_eq!(calls(&session), [REQUEST]);
    }
}

#[test]
fn the_key_lists_the_folder_everywhere_else() {
    let lists = |session: &Session| {
        calls(session).iter().any(|call| matches!(call, Call::List { .. } | Call::Open { .. }))
    };
    let mut session = with_shell();
    session.press("C-x o C-x C-j");
    assert!(lists(&session) && !calls(&session).contains(&REQUEST));
    let mut session = with_shell();
    session.press("C-x o C-h .");
    session.answer(Ok(Answer::Description { title: "one".into(), text: Vec::new() }));
    session.press("C-x C-j");
    assert!(lists(&session) && !calls(&session).contains(&REQUEST));
}

#[test]
fn the_output_can_be_opened_by_the_name_of_the_command() {
    let mut session = Session::with("one");
    session.press("M-x r e a d - t RET");
    assert_eq!(session.editor.message(), "No terminal is open");
    session.press("C-x t C-x C-j");
    assert_eq!(session.editor.message(), "The terminal is still starting");
    session.answer(Ok(Answer::Terminal { terminal: TERMINAL }));
    session.press("C-x o M-x r e a d - t RET");
    assert_eq!(calls(&session).last(), Some(&REQUEST));
    session.answer(Ok(Answer::Text("text".into())));
    assert!(session.editor.screen(20, 80).documentation.unwrap().mode.is_active);
}

const RESULTS: &str = "$ go test\n    a_test.go:2: wrong\nFAIL\n0123456789 0123456789 0123456789 \
    b_test.go:12:3: also\n$";

#[test]
fn a_click_or_return_on_a_link_of_the_output_opens_its_line() {
    let mut session = reading(RESULTS);
    let rows = pane(&mut session).rows.into_iter().enumerate();
    let links = rows.flat_map(|(at, row)| row.links.into_iter().map(move |cells| (at, cells)));
    assert_eq!(links.collect::<Vec<_>>(), [(1, 4..15), (3, 33..40), (4, 0..7)]);
    for (row, cell) in [(0, 2), (1, 2), (1, 17), (2, 0), (4, 9), (7, 0)] {
        click(&mut session, row, cell);
        assert_eq!(calls(&session), [], "{row} {cell}");
    }
    for (row, cell, path) in [(1, 4, "a_test.go"), (3, 35, "b_test.go"), (4, 2, "b_test.go")] {
        session.calls.clear();
        click(&mut session, row, cell);
        assert_eq!(calls(&session), [locate(path)]);
    }
    session.answer(Ok(Answer::Path("/a.rs".into())));
    assert_eq!(session.editor.document().selections().primary().head, 14);
    assert!(screen(&mut session).mode.is_active);

    session.press("C-x o M-< RET");
    assert_eq!(session.editor.message(), "No file and line in this line of the output");
    session.calls.clear();
    session.press("C-n RET");
    assert_eq!(calls(&session), [locate("a_test.go")]);
    session.answer(Ok(Answer::Path("/a.rs".into())));
    assert_eq!(session.editor.document().selections().primary().head, 4);
}

#[test]
fn a_selection_that_starts_in_a_link_opens_nothing() {
    let mut session = reading(RESULTS);
    session.take_click(1, 4);
    session.editor.select_in_pane(1, 13);
    let effects = session.editor.release();
    assert_eq!(effects, [Effect::OfferSelection("a_test.go".into())]);
    session.press("C-g");
    assert_eq!(session.editor.release(), []);
    // The button can go up outside of the window.
    session.take_click(1, 4);
    let effects = session.editor.click(0, 1, false);
    session.take(effects);
    assert_eq!(session.editor.release(), []);
    assert!(!calls(&session).contains(&locate("a_test.go")));
}

#[test]
fn the_newest_link_of_the_shell_opens_from_its_output_too() {
    let mut session = reading("a.go:1: old");
    show(&mut session, grid(&["b.go:2: new"]));
    session.press("M-g l");
    assert_eq!(calls(&session), [locate("b.go")]);
}

#[test]
fn the_output_stays_when_the_shell_ends() {
    let mut session = reading("a.go:1: old");
    session.editor.hear(Event::Ended { terminal: TERMINAL });
    let text = pane(&mut session);
    assert_eq!((text.lines()[0].as_str(), text.key_help), ("a.go:1: old", "q closes it"));
    session.press("RET");
    assert_eq!((calls(&session), session.editor.message()), (vec![], "No terminal is open"));
    session.press("a");
    assert!(session.editor.message().starts_with("Press q to close this pane"));
    session.press("q");
    let closed = screen(&mut session);
    assert!(closed.documentation.is_none() && closed.terminal.is_none() && closed.mode.is_active);

    let mut session = with_shell();
    session.press("C-x C-j");
    session.editor.hear(Event::Ended { terminal: TERMINAL });
    session.answer(Err(Problem::UnknownTerminal));
    let closed = screen(&mut session);
    assert!(closed.documentation.is_none() && closed.terminal.is_none() && closed.mode.is_active);
}

#[test]
fn an_error_returns_to_the_shell() {
    let mut session = with_shell();
    session.press("C-x C-j");
    session.answer(Err(Problem::System("no text".into())));
    assert!(is_live(&mut session));
    assert_eq!(session.editor.message(), "no text");
}

#[test]
fn the_output_is_the_buffer_of_the_terminal() {
    let mut session = reading("text");
    session.press("C-x b");
    assert_eq!(session.editor.offers()[0].0, "a.rs");
    assert_eq!(session.editor.offers().len(), 1);
    session.press("ESC C-x k");
    assert!(is_live(&mut session));
    assert_eq!((calls(&session), session.editor.prompt()), (vec![], None));
}

#[test]
fn a_new_command_in_the_terminal_shows_the_shell() {
    let mut session = reading("text");
    session.press("C-x o C-c t");
    session.answer(Ok(Answer::Command(vec!["go".into()])));
    let run = Call::Run { terminal: TERMINAL, folder: "/".into(), words: vec!["go".into()] };
    assert_eq!(calls(&session).last(), Some(&run));
    assert!(screen(&mut session).terminal.is_some());
}

/// The rows of the pane with matches: the row, the first and the last cell, and whether it is the
/// current match.
fn found(session: &mut Session) -> Vec<(usize, usize, usize, bool)> {
    let rows = pane(session).rows.into_iter().enumerate();
    let cells = |row, Found { cells, is_current, .. }| (row, cells.start, cells.end, is_current);
    rows.flat_map(|(row, line)| line.found.into_iter().map(move |found| cells(row, found)))
        .collect()
}

#[test]
fn a_search_in_the_output_finds_a_word_that_the_pane_splits() {
    let line = format!("{}needle{}", "-".repeat(37), "-".repeat(10));
    let mut session = reading(&format!("needle\n{line}\n$"));
    session.press("C-r n e e d l e");
    assert_eq!(screen(&mut session).note, "2 of 2");
    assert_eq!(found(&mut session), [(0, 0, 6, false), (1, 37, 40, true), (2, 0, 3, true)]);
    // The file above the pane has no marks.
    assert!(screen(&mut session).rows.iter().all(|row| row.found.is_empty()));
    session.press("C-r");
    assert_eq!(screen(&mut session).note, "1 of 2");
    session.press("RET");
    assert_eq!(pane(&mut session).mode.place, Some((1, 1)));
    assert_eq!(found(&mut session), []);
    session.press("C-SPC C-s d l e C-n");
    assert_eq!(session.calls, []);
}

#[test]
fn a_canceled_search_in_the_output_returns_to_its_start() {
    let mut session = reading(&numbers(100));
    let start = (lines(&mut session), pane(&mut session).mode.place);
    session.press("C-r 1 2");
    assert_ne!(lines(&mut session), start.0);
    session.press("C-g");
    assert_eq!((lines(&mut session), pane(&mut session).mode.place), start);
    assert_eq!(session.text(), "one\ntwo\nthree\n");
}

#[test]
fn a_search_in_the_output_ends_with_its_pane_or_its_width() {
    let mut session = reading(&numbers(100));
    session.press("C-r 1 2");
    session.editor.set_size(ROWS, 30);
    assert_eq!(screen(&mut session).bottom_cursor, None);
    session.press("C-r 1 2");
    assert!(screen(&mut session).bottom.starts_with("Search backward: 12"));
    // The wheel returns to the shell after the last line.
    session.editor.scroll_pane(200);
    session.editor.scroll_pane(1);
    assert_eq!(screen(&mut session).documentation, None);
    assert_eq!(screen(&mut session).bottom_cursor, None);
    session.press("a");
    assert!(matches!(session.calls[..], [Request { call: Call::Type { .. }, .. }]));
}

#[test]
fn a_line_of_the_output_has_the_number_of_its_text() {
    let mut session = reading(&format!("{}\nsecond\nthird", "-".repeat(100)));
    session.press("M-g g 2 : 3 RET");
    assert_eq!(pane(&mut session).mode.place, Some((2, 3)));
}

#[test]
fn a_search_in_the_output_extends_the_selection_of_its_own_mark() {
    let mut session = reading("one two three");
    session.press("M-< C-SPC C-s t w o RET M-w");
    assert_eq!(session.effects, [Effect::Copy("one two".into())]);
}

#[test]
fn the_mark_of_the_file_does_not_extend_a_search_in_the_output() {
    // Without a selection, `M-w` copies the whole output.
    let mut session = reading("one two three");
    session.press("C-x o C-SPC C-x o M-< C-s t w o RET M-w");
    assert_eq!(session.effects, [Effect::Copy("one two three".into())]);
}

#[test]
fn a_change_of_the_file_does_not_move_the_start_of_a_search_in_the_output() {
    let mut session = reading("one two three");
    let effects = session.editor.hear(Event::DiskChanged { file: FileId(0), is_gone: false });
    session.take(effects);
    session.press("M-< M-f C-s t h r");
    session.answer(Ok(Answer::Text("zero\nONE\ntwo\nthree\n".into())));
    session.press("C-g");
    assert_eq!(pane(&mut session).mode.place, Some((1, 4)));
}

#[test]
fn a_search_in_the_output_goes_on_when_the_file_above_closes() {
    let mut session = reading("one two three");
    session.press("C-x o x C-x k s");
    let format = session.calls.last().unwrap().id;
    session.press("C-x o M-< C-s t");
    session.reply(format, Err(Problem::NoServer));
    session.answer(Ok(Answer::Done));
    session.press("h r e e");
    let shown = screen(&mut session);
    assert_eq!((shown.bottom.as_str(), shown.note.as_str()), ("Search: three", "1 of 1"));
}

#[test]
fn a_search_in_the_output_does_not_go_on_in_the_file_when_a_test_starts() {
    let mut session = reading("one two three");
    session.press("C-c t C-s t w");
    session.answer(Ok(Answer::Command(vec!["go".into()])));
    assert!(screen(&mut session).terminal.is_some());
    assert_eq!(session.editor.prompt(), None);
    session.press("C-g");
    // The cursor of the file does not move to the start of the search in the output.
    assert_eq!(session.editor.document().selections().primary().head, 0);
}

#[test]
fn the_word_at_the_cursor_goes_into_the_input_beyond_a_split() {
    let mut session = reading(&format!("{}needle two", "-".repeat(37)));
    session.press("M-g g 1 : 3 8 RET C-s C-w");
    assert_eq!(screen(&mut session).bottom, "Search: needle");
    session.press("C-w");
    assert_eq!(screen(&mut session).bottom, "Search: needle two");
}

#[test]
fn a_search_backward_for_the_word_at_the_cursor_finds_it_after_a_split() {
    let mut session = reading(&format!("two\n{}two", "-".repeat(40)));
    // The cursor is before the split, and the word after it.
    session.press("M-g g 2 RET C-e C-r C-w");
    let shown = screen(&mut session);
    assert_eq!((shown.bottom.as_str(), shown.note.as_str()), ("Search backward: two", "2 of 2"));
}

#[test]
fn a_file_that_waited_for_a_search_appears_after_the_wheel_closes_the_output() {
    let mut session = reading("one two three");
    session.press("C-x o C-x C-f b RET");
    let open = session.calls.last().unwrap().id;
    session.press("C-x o C-s t");
    let path = "/b.rs".into();
    session.reply(open, Ok(Answer::Opened { file: FileId(1), path, text: "b".into() }));
    assert_eq!(session.editor.name(), "a.rs");
    session.editor.scroll_pane(1);
    assert_eq!((session.editor.prompt(), session.editor.name()), (None, "b.rs"));
}

#[test]
fn a_line_number_for_the_output_does_not_move_the_cursor_of_the_file() {
    let mut session = reading("one\ntwo\nthree");
    session.press("C-c t M-g g 3");
    session.answer(Ok(Answer::Command(vec!["go".into()])));
    session.press("RET");
    assert_eq!(session.editor.document().selections().primary().head, 0);
}

#[test]
fn a_click_after_the_end_of_a_line_does_not_open_its_link() {
    let mut session = reading("error: wrong\n  --> src/lib.rs:3:5\n$ a.go:1");
    for (row, cell) in [(6, 3), (2, 20), (1, 30)] {
        click(&mut session, row, cell);
        assert_eq!(calls(&session), [], "{row} {cell}");
    }
    click(&mut session, 1, 19);
    assert_eq!(calls(&session), [locate("src/lib.rs")]);
}

#[test]
fn a_word_that_the_pane_splits_is_one_word_for_the_movement_keys() {
    let mut session = reading(&format!("{}needle {}", "-".repeat(37), "-".repeat(50)));
    let column = |session: &mut Session| pane(session).mode.place.unwrap().1;
    session.press("M-< M-f");
    assert_eq!(column(&mut session), 44);
    session.press("M-b");
    assert_eq!(column(&mut session), 38);
}

#[test]
fn each_key_moves_the_cursor_over_one_character_of_a_wrapped_line() {
    let mut session = reading(&"0123456789".repeat(5));
    let column = |session: &mut Session| pane(session).mode.place.unwrap().1;
    session.press("M-<");
    for expected in 2..=45 {
        session.press("C-f");
        assert_eq!(column(&mut session), expected);
    }
    for expected in (1..45).rev() {
        session.press("C-b");
        assert_eq!(column(&mut session), expected);
    }
}

#[test]
fn the_search_adds_a_whole_word_that_the_pane_splits() {
    let mut session = reading(&format!("{}needle {}", "-".repeat(37), "-".repeat(50)));
    session.press("M-< C-s n e C-w");
    assert_eq!(session.editor.prompt().unwrap().input, "needle");
}

#[test]
fn a_drag_over_the_edge_of_a_wrapped_line_without_a_character_selects_nothing() {
    let mut session = reading(&"0123456789".repeat(5));
    let effects = session.editor.click_pane(Some((0, 40)));
    session.take(effects);
    session.editor.select_in_pane(1, 0);
    assert_eq!(session.editor.release(), []);
}
