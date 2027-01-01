//! Panes of the window: how they open and close, and what each of them shows.
#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod session;

use session::{Session, line};
use text_editor_protocol::{Answer, Call, Event, FileId, Grid, Hue, Run, Scrollback, TerminalId};
use text_editor_window::{Extent, FilePane, PaneId, Row, Screen, Slot};

const B: FileId = FileId(1);
const TERMINAL: TerminalId = TerminalId(0);
const ROWS: usize = 30;
const CELLS: usize = 100;

fn with(text: &str) -> Session {
    let mut session = Session::with(text);
    session.editor.set_size(ROWS, CELLS);
    session
}

/// A file with 100 numbered lines.
fn numbered() -> Session {
    with(&(1..=100).map(|number| number.to_string()).collect::<Vec<_>>().join("\n"))
}

/// Opens a shell, which gets the keyboard focus.
fn open_shell(session: &mut Session) {
    session.press("C-x t");
    session.answer(Ok(Answer::Terminal { terminal: TERMINAL }));
    let run = Run {
        cell: 0,
        text: "$ live".into(),
        width: 6,
        fore: Hue::Text,
        back: Hue::Page,
        is_bold: false,
    };
    let grid = Grid { rows: vec![vec![run]], scrollback: Scrollback::HasLines, ..Grid::default() };
    session.editor.hear(Event::Terminal { terminal: TERMINAL, grid });
    session.calls.clear();
}

fn screen(session: &mut Session) -> Screen {
    session.editor.screen(ROWS, CELLS - 2)
}

/// The number of the pane with the current file.
fn current(session: &mut Session) -> PaneId {
    screen(session).pane
}

fn sizes(session: &mut Session) -> Vec<(Slot, usize, usize)> {
    let screen = screen(session);
    let all = [Slot::Tool].into_iter().chain((0..9).map(Slot::File));
    let size = |slot| screen.layout.find(slot).map(|own: Extent| (slot, own.rows, own.cells));
    all.filter_map(size).collect()
}

fn only_other(session: &mut Session) -> FilePane {
    let [pane] = <[_; 1]>::try_from(screen(session).others).unwrap();
    pane
}

fn first_line(session: &mut Session) -> String {
    line(&screen(session).rows[0])
}

/// The sizes of the terminal that the host gets after a frame.
fn resized(session: &mut Session) -> Vec<(u16, u16)> {
    let effects = session.editor.after_screen();
    session.take(effects);
    let size = |call: &Call| match call {
        Call::Resize { rows, cells, .. } => Some((*rows, *cells)),
        _ => None,
    };
    session.calls.iter().filter_map(|request| size(&request.call)).collect()
}

#[test]
fn a_split_shows_the_file_twice_and_keeps_the_focus() {
    let mut session = with("one\ntwo");
    session.press("C-x 2");
    assert_eq!(sizes(&mut session), [(Slot::File(0), 14, CELLS), (Slot::File(1), 14, CELLS)]);
    let other = only_other(&mut session);
    assert_eq!((other.pane, line(&other.rows[0])), (1, "one".into()));
    assert_eq!(other.mode.name, "a.rs");
    assert_eq!(current(&mut session), 0);

    session.press("C-x 0 C-x 3");
    let cells = CELLS - 3;
    let halves = [(Slot::File(1), ROWS, cells.div_ceil(2)), (Slot::File(2), ROWS, cells / 2)];
    assert_eq!(sizes(&mut session), halves);
}

#[test]
fn the_text_of_both_panes_follows_each_change() {
    let mut session = with("one\ntwo\nthree");
    session.press("C-x 2 C-n X");
    let text = |rows: &[Row]| rows.iter().map(line).collect::<Vec<_>>();
    let shown = screen(&mut session);
    assert_eq!(text(&shown.rows)[..3], ["one", "Xtwo", "three"]);
    assert_eq!(text(&shown.others[0].rows)[..3], ["one", "Xtwo", "three"]);

    // The other pane has its own cursor, which is still at the start.
    session.press("C-x o Y");
    assert_eq!(session.text(), "Yone\nXtwo\nthree");
    session.press("C-x o Z");
    assert_eq!(session.text(), "Yone\nXZtwo\nthree");
}

/// Undo takes back only the text that was typed in one pane.
#[test]
fn a_change_of_the_pane_ends_the_undo_step() {
    let mut session = with("12345\n1\n12345");
    session.press("C-x 2 a C-x o b");
    assert_eq!(session.text(), "ba12345\n1\n12345");
    session.press("C-/");
    assert_eq!(session.text(), "a12345\n1\n12345");
    session.press("C-/");
    assert_eq!(session.text(), "12345\n1\n12345");

    // The column of the last movement in the other pane does not count here.
    session.press("C-n C-x o C-e C-n C-x o C-n x");
    assert_eq!(session.text(), "12345\n1\nx12345");
    session.press("C-x o y C-x 0 z C-/");
    assert_eq!(session.text(), "12345\n1y\nx12345");
}

#[test]
fn each_pane_scrolls_by_itself() {
    let mut session = numbered();
    session.press("C-x 2 M->");
    assert_eq!(line(screen(&mut session).rows.last().unwrap()), "100");
    assert_eq!(line(&only_other(&mut session).rows[0]), "1");

    session.press("C-x o");
    assert_eq!(first_line(&mut session), "1");
    assert_eq!(line(only_other(&mut session).rows.last().unwrap()), "100");

    // The wheel scrolls the pane under the pointer, and the focus stays.
    session.editor.scroll_file(0, -10);
    assert_eq!(line(only_other(&mut session).rows.last().unwrap()), "90");
    assert_eq!((current(&mut session), first_line(&mut session)), (1, "1".into()));
}

#[test]
fn a_shorter_version_from_the_disk_leaves_the_cursor_of_each_pane_visible() {
    let mut session = numbered();
    session.press("C-x 3 M-> C-x o M->");
    screen(&mut session);
    let effects = session.editor.hear(Event::DiskChanged { file: FileId(0), is_gone: false });
    session.take(effects);
    session.answer(Ok(Answer::Text("1\n2\n3\n".into())));
    let has_cursor = |rows: &[Row]| rows.iter().any(|row| !row.cursors.is_empty());
    let shown = screen(&mut session);
    assert_eq!((line(&shown.rows[0]), line(&shown.others[0].rows[0])), ("1".into(), "1".into()));
    assert!(has_cursor(&shown.rows));
    session.press("C-/");
    assert_eq!(session.text().lines().count(), 100);
    assert!(has_cursor(&screen(&mut session).rows));
    session.press("C-x o");
    assert!(has_cursor(&screen(&mut session).rows));
}

#[test]
fn a_pane_has_more_rows_while_the_one_below_slides() {
    let mut session = numbered();
    session.editor.set_motion(true);
    session.press("C-x 3");
    assert_eq!(only_other(&mut session).rows.len(), ROWS);
    session.press("C-x t");
    let (above, all) = (only_other(&mut session), screen(&mut session).layout);
    let shown = all.find(Slot::File(above.pane)).unwrap().shown;
    assert!(shown < ROWS && above.rows.len() == shown + ROWS);
    session.press("a");
    assert_eq!(only_other(&mut session).rows.len(), shown);
}

#[test]
fn panes_show_different_files() {
    let mut session = with("one");
    session.press("C-x 2 C-x o");
    session.open(B, "/b.rs", "two");
    assert_eq!(first_line(&mut session), "two");
    let other = only_other(&mut session);
    assert_eq!((line(&other.rows[0]), &*other.mode.name), ("one".into(), "a.rs"));

    session.press("X C-x o Y");
    assert_eq!(session.text(), "Yone");
    assert_eq!(line(&only_other(&mut session).rows[0]), "Xtwo");
}

#[test]
fn a_new_split_shows_the_file_that_no_pane_shows_first() {
    let mut session = with("one");
    session.open(B, "/b.rs", "two");
    session.press("C-x 2 C-x o C-x b");
    // The first offer is the file that is not on the screen.
    session.press("RET");
    assert_eq!(first_line(&mut session), "one");
    assert_eq!(line(&only_other(&mut session).rows[0]), "two");
}

#[test]
fn closing_a_pane_keeps_its_file() {
    let mut session = with("one");
    session.press("C-x 2 C-x o");
    session.open(B, "/b.rs", "two");
    session.press("C-x 0");
    assert_eq!(first_line(&mut session), "one");
    assert_eq!(screen(&mut session).others, []);
    session.press("C-x b RET");
    assert_eq!(first_line(&mut session), "two");

    session.press("C-x 0");
    assert_eq!(session.editor.message(), "This is the only pane");
    session.press("C-x 1");
    assert_eq!(session.editor.message(), "This is the only pane");
}

#[test]
fn closing_the_others_leaves_one_pane() {
    let mut session = with("one");
    session.press("C-x 2 C-x 3 C-x o C-x o");
    assert_eq!(sizes(&mut session).len(), 3);
    let own = current(&mut session);
    session.press("C-x 1");
    assert_eq!(sizes(&mut session), [(Slot::File(own), ROWS, CELLS)]);
}

#[test]
fn closing_a_file_shows_another_one_in_all_its_panes() {
    let mut session = with("one");
    session.open(B, "/b.rs", "two");
    session.press("C-x 2 C-x k");
    assert_eq!(first_line(&mut session), "one");
    assert_eq!(line(&only_other(&mut session).rows[0]), "one");
    assert_eq!(current(&mut session), 0);
}

#[test]
fn the_focus_goes_round_all_panes() {
    let mut session = with("one");
    open_shell(&mut session);
    session.press("C-x o C-x 3");
    let mut order = Vec::new();
    for _ in 0..4 {
        let screen = screen(&mut session);
        let in_shell = screen.terminal.is_some_and(|pane| pane.is_active);
        order.push(if in_shell { Slot::Tool } else { Slot::File(screen.pane) });
        session.press("C-x o");
    }
    assert_eq!(order, [Slot::File(0), Slot::File(1), Slot::Tool, Slot::File(0)]);
}

#[test]
fn a_closed_terminal_continues_without_a_pane() {
    let mut session = with("one");
    open_shell(&mut session);
    session.press("C-x 0");
    let shown = screen(&mut session);
    assert!(shown.terminal.is_none());
    assert_eq!(shown.layout.find(Slot::File(0)).unwrap().rows, ROWS);

    session.press("C-x t");
    let starts = |call: &Call| matches!(call, Call::StartTerminal { .. });
    assert!(!session.calls.iter().any(|request| starts(&request.call)));
    assert!(screen(&mut session).terminal.unwrap().is_active);
}

#[test]
fn a_terminal_can_fill_the_window() {
    let mut session = with("one");
    open_shell(&mut session);
    session.press("C-x 1");
    assert_eq!(sizes(&mut session), [(Slot::Tool, ROWS, CELLS)]);
    assert_eq!(resized(&mut session), [(30, 100)]);

    // The file returns beside the terminal, or above it.
    session.press("C-x 3");
    let cells = CELLS - 3;
    let halves = [(Slot::Tool, ROWS, cells.div_ceil(2)), (Slot::File(0), ROWS, cells / 2)];
    assert_eq!(sizes(&mut session), halves);
    session.press("C-x 1 C-x b");
    session.press("RET");
    let slots: Vec<_> = sizes(&mut session).into_iter().map(|(slot, ..)| slot).collect();
    assert_eq!(slots, [Slot::Tool, Slot::File(0)]);
}

#[test]
fn a_terminal_gets_the_size_of_its_pane() {
    let mut session = with("one");
    open_shell(&mut session);
    session.press("C-x 3");
    let own = screen(&mut session).layout.find(Slot::Tool).unwrap();
    assert_eq!(own.cells, (CELLS - 3).div_ceil(2));
    let size = (own.rows.try_into().unwrap(), own.cells.try_into().unwrap());
    assert_eq!(resized(&mut session), [size]);
}

#[test]
fn the_border_moves_and_the_panes_become_even_again() {
    let mut session = with("one");
    session.press("C-x 3");
    session.editor.move_border(0, 30, CELLS - 3);
    assert_eq!(sizes(&mut session), [(Slot::File(0), ROWS, 67), (Slot::File(1), ROWS, 30)]);
    session.press("C-x +");
    assert_eq!(sizes(&mut session), [(Slot::File(0), ROWS, 49), (Slot::File(1), ROWS, 48)]);
}

#[test]
fn a_small_pane_is_not_split() {
    let mut session = with("one");
    session.press("C-x 3 C-x 3 C-x 3");
    assert_eq!(session.editor.message(), "This pane is too small for a split");
    assert_eq!(sizes(&mut session).len(), 3);

    // A window that has become too small shows the pane with the focus.
    session.editor.set_size(ROWS, 50);
    assert_eq!(sizes(&mut session), [(Slot::File(0), ROWS, 50)]);
    session.press("C-x o");
    assert_eq!(sizes(&mut session), [(Slot::File(2), ROWS, 50)]);
    session.editor.set_size(ROWS, CELLS);
    assert_eq!(sizes(&mut session).len(), 3);
}

#[test]
fn a_click_moves_the_focus_unless_a_question_waits() {
    let mut session = with("one");
    session.press("C-x 2");
    assert!(session.editor.enter_file(1));
    assert_eq!(current(&mut session), 1);
    session.press("C-x C-f");
    assert!(!session.editor.enter_file(0));
    assert_eq!(current(&mut session), 1);
}

#[test]
fn a_search_ends_in_its_pane() {
    let mut session = with("one two one");
    session.press("C-x 2 C-s o n e");
    assert_eq!(screen(&mut session).others[0].rows[0].found, []);
    assert!(session.editor.enter_file(1));
    assert_eq!(session.editor.message(), "");
    assert_eq!(screen(&mut session).rows[0].found, []);
}

#[test]
fn a_document_covers_the_terminal_in_its_place() {
    let mut session = with("one");
    open_shell(&mut session);
    session.press("C-x 3 C-x C-j");
    session.answer(Ok(Answer::Text("old\n$ live".into())));
    let screen = screen(&mut session);
    let own = screen.layout.find(Slot::Tool).unwrap();
    assert_eq!(own.cells, (CELLS - 3).div_ceil(2));
    assert_eq!(screen.documentation.unwrap().height, own.rows);
}
