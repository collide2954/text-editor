#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod session;

use proptest::prelude::*;
use session::Session;
use text_editor_protocol::{
    Answer, Call, CellResult, Event, FileId, Problem, ResultKind, ResultLine,
};
use text_editor_window::{Screen, Tone};

const FILE: FileId = FileId(0);

/// A result with some lines below the line that starts at a position.
fn result(position: usize, lines: &[&str]) -> CellResult {
    let line = |text: &&str| ResultLine { text: (*text).to_owned(), kind: ResultKind::Output };
    let lines = lines.iter().map(line).collect();
    CellResult { position, is_old: false, runs: false, lines }
}

fn show(session: &mut Session, edits: u64, results: Vec<CellResult>) {
    session.editor.hear(Event::Results { file: FILE, edits, results });
}

/// The rows of a screen, with `|` before the rows of a result.
fn rows(screen: &Screen) -> Vec<String> {
    let row = |row: &text_editor_window::Row| {
        let mark = if row.result.is_some() { "|" } else { "" };
        format!("{mark}{}", row.text())
    };
    screen.rows.iter().map(row).collect()
}

/// Four lines of text, with two rows below the second one.
fn four() -> Session {
    let mut session = Session::with("one\ntwo\nthree\nfour");
    show(&mut session, 0, vec![result(4, &["a", "b"])]);
    session
}

#[test]
fn a_result_stands_below_its_line() {
    let screen = four().editor.screen(10, 40);
    assert_eq!(rows(&screen), ["one", "two", "|a", "|b", "three", "four"]);
    let lines: Vec<_> = screen.rows.iter().map(|row| row.line).collect();
    assert_eq!(lines, [1, 2, 2, 2, 3, 4]);
    let tones: Vec<_> = screen.rows.iter().filter_map(|row| row.result).collect();
    assert_eq!(tones, [Tone::Fresh; 2]);
}

#[test]
fn old_results_errors_and_notes_have_their_tone() {
    let mut session = Session::with("one\ntwo");
    let line = |kind| ResultLine { text: "x".into(), kind };
    let lines = [ResultKind::Output, ResultKind::Error, ResultKind::Note].map(line).to_vec();
    let fresh = CellResult { position: 0, is_old: false, runs: false, lines };
    let old = CellResult { position: 4, is_old: true, ..fresh.clone() };
    show(&mut session, 0, vec![fresh, old]);
    let screen = session.editor.screen(10, 40);
    let tones: Vec<_> = screen.rows.iter().filter_map(|row| row.result).collect();
    assert_eq!(tones[..3], [Tone::Fresh, Tone::Error, Tone::Quiet]);
    assert_eq!(tones[3..], [Tone::Quiet; 3]);
}

#[test]
fn a_result_moves_with_its_line() {
    let mut session = four();
    session.press("RET");
    let moved = ["", "one", "two", "|a", "|b", "three", "four"];
    assert_eq!(rows(&session.editor.screen(10, 40)), moved);
    // A line that opens above the last line of a cell belongs to the cell.
    session.press("down home RET");
    let moved = ["", "one", "", "two", "|a", "|b", "three", "four"];
    assert_eq!(rows(&session.editor.screen(10, 40)), moved);
    // The host tells about the text before both changes.
    show(&mut session, 0, vec![result(4, &["c"])]);
    let moved = ["", "one", "", "two", "|c", "three", "four"];
    assert_eq!(rows(&session.editor.screen(10, 40)), moved);
}

#[test]
fn the_cursor_stays_on_the_screen_when_results_take_its_rows() {
    let mut session = four();
    session.press("M->");
    let screen = session.editor.screen(4, 40);
    assert_eq!(rows(&screen), ["|a", "|b", "three", "four"]);
    assert!(screen.rows[3].is_current);
    session.press("up up");
    assert_eq!(rows(&session.editor.screen(4, 40)), ["two", "|a", "|b", "three"]);
}

#[test]
fn the_wheel_goes_through_a_result_row_by_row() {
    let mut session = four();
    session.editor.screen(3, 40);
    let mut first = |lines| {
        session.editor.scroll(lines);
        rows(&session.editor.screen(3, 40))[0].clone()
    };
    assert_eq!([1, 1, 1, 1].map(&mut first), ["two", "|a", "|b", "three"]);
    assert_eq!([-1, -1, -1, 99].map(&mut first), ["|b", "|a", "two", "four"]);
}

#[test]
fn a_click_finds_the_line_below_a_result() {
    let mut session = four();
    session.editor.screen(10, 40);
    let mut click = |row, cell| {
        session.editor.click(row, cell, false);
        session.editor.document().selections().primary().head
    };
    assert_eq!(click(4, 2), 10);
    // A row of a result stands for the end of its line.
    assert_eq!(click(2, 1), 7);
    assert_eq!(click(1, 1), 5);
    assert_eq!(click(9, 0), 18);
}

#[test]
fn a_page_goes_as_far_as_the_rows() {
    let text = "x\n".repeat(50);
    let mut session = Session::with(&text);
    let lines = ["r"; 20];
    show(&mut session, 0, vec![result(6, &lines)]);
    session.editor.screen(12, 40);
    let mut line = |keys: &str| {
        session.press(keys);
        session.editor.screen(12, 40);
        session
            .editor
            .document()
            .text()
            .place(session.editor.document().selections().primary().head)
            .line
    };
    // Ten rows from line 1 are in the result of line 4, and the cursor goes to the next line.
    assert_eq!(line("next"), 4);
    assert_eq!(line("next"), 14);
    assert_eq!(line("prior"), 4);
}

#[test]
fn a_long_line_of_a_result_is_cut_and_does_not_move_sideways() {
    let mut session = Session::with(&format!("{}\nb", "0123456789".repeat(3)));
    show(&mut session, 0, vec![result(0, &["abcdefghijklmnopqrstuvwxyz", "a\tb"])]);
    session.press("end");
    let screen = session.editor.screen(5, 20);
    assert_eq!(rows(&screen)[1..3], ["|abcdefghijklmnopqrst", "|a   b"]);
    assert_eq!(screen.rows[1].fringe.is_cut, [false, true]);
}

#[test]
fn a_key_asks_the_host_to_run_the_cell_at_the_cursor() {
    let mut session = four();
    session.press("down C-c C-c");
    let [.., request] = &session.calls[..] else { panic!() };
    assert_eq!(request.call, Call::RunCell { file: FILE, position: 4 });
    session.answer(Err(Problem::NoCell));
    assert_eq!(session.editor.screen(10, 40).bottom, "The cursor is not in a cell");
    session.press("C-c C-i");
    assert_eq!(session.editor.screen(10, 40).bottom, "No cell runs");
    show(&mut session, 0, vec![CellResult { runs: true, ..result(4, &[]) }]);
    session.press("C-c C-i");
    assert_eq!(session.calls.last().unwrap().call, Call::StopCells { file: FILE });
}

fn not_allowed() -> Result<Answer, Problem> {
    let (plugin, name, program) = ("studio".into(), "Studio".into(), "python3".into());
    Err(Problem::NotAllowed { plugin, name, program })
}

#[test]
fn a_cell_runs_after_a_yes_for_its_program() {
    let mut session = four();
    session.press("down C-c C-c");
    let last = session.calls.last().unwrap().id;
    session.press("C-home RET M->");
    session.reply(last, not_allowed());
    let question = "The Studio plugin wants to run python3. C-c y allows it, C-c n does not.";
    assert_eq!(session.editor.screen(10, 40).bottom, question);
    session.calls.clear();
    session.press("C-c y");
    let calls: Vec<_> = session.calls.iter().map(|request| request.call.clone()).collect();
    let allow = Call::Allow { plugin: "studio".into(), program: "python3".into() };
    assert_eq!(calls, [allow, Call::RunCell { file: FILE, position: 5 }]);
}

#[test]
fn a_no_for_the_program_of_a_cell_lasts_until_the_next_run() {
    let mut session = four();
    for _ in 0..2 {
        session.press("C-c C-c");
        session.answer(not_allowed());
        session.press("C-c C-c");
        session.answer(not_allowed());
        assert!(session.editor.screen(10, 40).bottom.contains("wants to run python3"));
        session.press("C-c n");
        let refusal = "The Studio plugin does not run python3";
        assert_eq!(session.editor.screen(10, 40).bottom, refusal);
        session.press("left");
        assert_eq!(session.editor.screen(10, 40).bottom, "");
    }
}

#[test]
fn the_mode_line_says_that_a_cell_runs() {
    let mut session = four();
    let language = Event::Language { file: FILE, name: Some("Quarto".into()) };
    session.editor.hear(language);
    assert_eq!(session.editor.screen(10, 40).mode.language, "Quarto");
    let runs = CellResult { runs: true, ..result(4, &["a"]) };
    show(&mut session, 0, vec![runs]);
    assert_eq!(session.editor.screen(10, 40).mode.language, "Quarto:run");
}

#[test]
fn a_new_result_comes_onto_the_screen() {
    let text = "x\n".repeat(20);
    let mut session = Session::with(&text);
    session.press("down down down");
    let first = |session: &mut Session| session.editor.screen(5, 40).rows[0].clone();
    assert_eq!(first(&mut session).line, 1);
    session.press("C-c C-c");
    show(&mut session, 0, vec![result(6, &["a", "b"])]);
    let screen = session.editor.screen(5, 40);
    assert_eq!(rows(&screen), ["x", "x", "x", "|a", "|b"]);
    // The line with the cursor stays, also when the result is longer than the screen.
    show(&mut session, 0, vec![result(6, &["a"; 20])]);
    let screen = session.editor.screen(5, 40);
    assert_eq!(rows(&screen), ["x", "|a", "|a", "|a", "|a"]);
    assert!(screen.rows[0].is_current);
    // Nothing moves on its own after the next key.
    session.press("up");
    show(&mut session, 0, vec![result(6, &["a", "b"])]);
    assert_eq!(first(&mut session).line, 3);
}

#[test]
fn the_cursor_keeps_its_row_when_a_result_above_it_grows() {
    let text = "x\n".repeat(20);
    let mut session = Session::with(&text);
    session.editor.screen(8, 40);
    session.press("next next up");
    let current = |session: &mut Session| {
        let screen = session.editor.screen(8, 40);
        (screen.rows.iter().position(|row| row.is_current), screen.top)
    };
    let (row, top) = current(&mut session);
    for height in [3, 30, 1] {
        show(&mut session, 0, vec![result(2, &vec!["a"; height])]);
        assert_eq!(current(&mut session), (row, top + height));
    }
    // The line stays when the cursor is off the screen.
    session.editor.scroll(-99);
    session.editor.scroll(3);
    let screen = session.editor.screen(8, 40);
    assert_eq!((screen.rows[0].line, screen.top), (3, 3));
    show(&mut session, 0, vec![result(2, &["a"; 5])]);
    let screen = session.editor.screen(8, 40);
    assert_eq!((screen.rows[0].line, screen.top), (3, 7));
}

proptest! {
    #[test]
    fn the_cursor_is_where_the_screen_shows_it(
        heights in prop::collection::vec(0usize..6, 1..12),
        steps in prop::collection::vec((0usize..6, -7isize..7), 1..30),
        rows in 1usize..9,
    ) {
        let mut session = Session::with(&vec!["ab"; heights.len()].join("\n"));
        let results = heights.iter().enumerate();
        let results = results.map(|(line, &height)| result(line * 3, &vec!["r"; height]));
        show(&mut session, 0, results.collect());
        for (step, lines) in steps {
            match step {
                0 => session.press("down"),
                1 => session.press("up"),
                2 => session.press("next"),
                3 => session.press("prior"),
                4 => session.press("M->"),
                _ => session.editor.scroll(lines),
            }
            let screen = session.editor.screen(rows, 40);
            // The rows follow each other as they do in the full text.
            let all = heights.iter().enumerate();
            let all = all.flat_map(|(line, height)| (0..=*height).map(move |row| (line + 1, row > 0)));
            let all: Vec<_> = all.collect();
            let shown: Vec<_> =
                screen.rows.iter().map(|row| (row.line, row.result.is_some())).collect();
            prop_assert!(!shown.is_empty());
            prop_assert_eq!(&all[screen.top..screen.top + shown.len()], &shown[..]);
            let current = screen.rows.iter().position(|row| row.is_current);
            if step < 5 {
                let row = current.unwrap();
                let head = session.editor.document().selections().primary().head;
                let cell = screen.rows[row].cursors[0];
                session.editor.click(row, cell, false);
                let clicked = session.editor.document().selections().primary().head;
                prop_assert_eq!(clicked, head);
            }
        }
    }
}
