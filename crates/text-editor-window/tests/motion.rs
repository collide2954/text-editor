#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod session;

use session::Session;
use text_editor_protocol::{Answer, Entry, Event, Fault, FileId, Passage, Spot, TerminalId};
use text_editor_text::{Change, Edit};
use text_editor_window::{Moves, Pane, Row, Screen};

const FILE: FileId = FileId(0);

/// A file with 100 lines in a window with motion.
fn session() -> Session {
    let mut session = Session::with(&"x\n".repeat(99));
    session.editor.set_motion(true);
    session.editor.set_size(20, 40);
    screen(&mut session);
    session
}

fn screen(session: &mut Session) -> Screen {
    session.editor.screen(20, 40)
}

fn moves(session: &mut Session) -> Moves {
    screen(session).moves
}

fn press(session: &mut Session, keys: &str) -> Screen {
    session.press(keys);
    screen(session)
}

fn lines(rows: &[Row]) -> Vec<usize> {
    rows.iter().map(|row| row.line).collect()
}

fn spot(path: &str) -> Answer {
    Answer::Spots(vec![Spot { path: path.into(), position: 150 }])
}

fn description() -> Answer {
    let text = vec![Passage { text: "Gives one.".into(), ..Passage::default() }];
    Answer::Description { title: "fn one() -> u8".into(), text }
}

#[test]
fn a_scroll_glides_until_the_next_key() {
    let mut session = session();
    let mut last = None;
    for keys in ["M->", "M-v", "M-<", "M->"] {
        let text = press(&mut session, keys).moves.text;
        assert!(text.is_some() && text != last, "{keys}");
        assert_eq!(moves(&mut session).text, text);
        last = text;
    }
    assert_eq!(press(&mut session, "x").moves, Moves::default());
    session.editor.scroll(-9);
    let first = moves(&mut session).text;
    session.editor.scroll(-9);
    assert!(first.is_some() && moves(&mut session).text > first);
    session.editor.click(1, 0, false);
    assert_eq!(moves(&mut session), Moves::default());
}

#[test]
fn the_cursor_takes_the_text_along_without_a_glide() {
    let mut session = session();
    for _ in 0..30 {
        assert_eq!(press(&mut session, "down").moves, Moves::default());
    }
    assert_eq!(press(&mut session, "RET").moves, Moves::default());
    assert!(lines(&screen(&mut session).rows)[0] > 1);
}

#[test]
fn a_jump_glides_in_its_file_but_not_to_another() {
    let mut session = session();
    session.press("M-.");
    session.answer(Ok(spot("/a.rs")));
    let there = moves(&mut session).text;
    assert!(there.is_some());
    assert!(press(&mut session, "M-,").moves.text > there);

    let fault = Fault { start: 150, end: 151, is_error: true, message: "bad".into() };
    session.editor.hear(Event::Faults { file: FILE, index: 0, edits: 0, faults: vec![fault] });
    assert!(press(&mut session, "M-g n").moves.text.is_some());

    session.press("M-.");
    session.answer(Ok(spot("/b.rs")));
    let text = "x\n".repeat(99);
    session.answer(Ok(Answer::Opened { file: FileId(1), path: "/b.rs".into(), text }));
    let screen = screen(&mut session);
    let only_light = |moves: Moves| moves == Moves { pulse: moves.pulse, ..Moves::default() };
    assert!(screen.mode.name == "b.rs" && only_light(screen.moves));
    assert!(only_light(press(&mut session, "M-,").moves));
}

#[test]
fn a_jump_lights_up_its_line_until_the_next_key() {
    let mut session = session();
    let pulse = |session: &mut Session, keys: &str| {
        session.press(keys);
        moves(session).pulse
    };
    assert_eq!(pulse(&mut session, "down"), None);
    let first = pulse(&mut session, "M-g g 5 RET");
    assert!(first.is_some());
    assert_eq!(moves(&mut session).pulse, first);
    assert_eq!(pulse(&mut session, "down"), None);
    session.press("M-.");
    session.answer(Ok(spot("/a.rs")));
    assert!(moves(&mut session).pulse > first);
    assert!(pulse(&mut session, "M-,") > first);
    // A search marks its match, and the mouse points at its line.
    assert_eq!(pulse(&mut session, "C-s x"), None);
    session.press("C-g");
    session.editor.click(2, 0, false);
    assert_eq!(moves(&mut session).pulse, None);
}

#[test]
fn a_question_has_a_light_that_appears_once() {
    let mut session = session();
    session.press("x");
    assert_eq!(moves(&mut session).glow, None);
    let asked = press(&mut session, "C-x k");
    assert!(asked.has_question && asked.moves.glow.is_some());
    assert!(!press(&mut session, "n").has_question);
}

#[test]
fn a_change_of_the_host_does_not_glide() {
    let mut session = session();
    session.editor.scroll(30);
    let before = moves(&mut session);
    session.press("C-x C-s");
    let format = session.calls.last().unwrap().id;
    session.editor.scroll(30);
    let after = moves(&mut session);
    assert!(after.text > before.text);
    let change = Change::new(vec![Edit::new(2..2, "b\nb\n")]).unwrap();
    session.reply(format, Ok(Answer::Change(change)));
    assert_eq!(moves(&mut session), after);
}

#[test]
fn a_glide_has_the_rows_around_the_screen() {
    let mut session = session();
    let still = press(&mut session, "down");
    assert!(still.above.is_empty() && still.below.is_empty());
    session.editor.scroll(30);
    let screen = screen(&mut session);
    assert_eq!(lines(&screen.above), (11..31).collect::<Vec<_>>());
    assert_eq!(lines(&screen.rows), (31..51).collect::<Vec<_>>());
    assert_eq!(lines(&screen.below), (51..71).collect::<Vec<_>>());
    let end = press(&mut session, "M->");
    assert_eq!((lines(&end.rows).last(), end.below.len()), (Some(&100), 0));
    assert_eq!(press(&mut session, "M-<").above.len(), 0);
}

#[test]
fn the_pane_slides_and_pushes_the_text() {
    let mut session = session();
    session.press("M->");
    let open = press(&mut session, "C-x t");
    assert!(open.moves.pane.is_some() && open.moves.text.is_some());
    session.answer(Ok(Answer::Terminal { terminal: TerminalId(0) }));
    assert_eq!(press(&mut session, "l").moves, Moves::default());

    session.editor.hear(Event::Ended { terminal: TerminalId(0) });
    let closed = screen(&mut session);
    assert!(closed.moves.pane > open.moves.pane && closed.terminal.is_none());
    assert!(matches!(closed.leaving, Some(Pane::Terminal(pane)) if pane.height == 8));
    assert_eq!(press(&mut session, "left").leaving, None);
}

#[test]
fn the_documentation_slides_unless_the_terminal_is_there() {
    let mut session = session();
    session.press("C-h .");
    session.answer(Ok(description()));
    let open = moves(&mut session).pane;
    assert!(open.is_some());
    let closed = press(&mut session, "q");
    assert!(closed.moves.pane > open);
    let Some(Pane::Documentation(pane)) = closed.leaving else { panic!("{closed:?}") };
    assert_eq!(pane.lines()[0], "fn one() -> u8");

    press(&mut session, "C-x t");
    session.press("C-x o C-h .");
    session.answer(Ok(description()));
    assert_eq!(moves(&mut session).pane, None);
    let closed = press(&mut session, "q");
    assert_eq!((closed.moves.pane, closed.leaving), (None, None));
}

#[test]
fn a_list_fades_in_once() {
    let mut session = session();
    let choices = press(&mut session, "M-x").moves.list;
    assert!(choices.is_some());
    assert_eq!(press(&mut session, "s").moves.list, None);
    assert_eq!(press(&mut session, "C-g").moves.list, None);
    assert!(press(&mut session, "M-x").moves.list > choices);
}

#[test]
fn nothing_moves_without_animations() {
    let mut session = session();
    session.editor.set_motion(false);
    for keys in ["M->", "C-x t", "C-x o", "M-x"] {
        let screen = press(&mut session, keys);
        assert_eq!((screen.moves, screen.above.len()), (Moves::default(), 0), "{keys}");
    }
}

#[test]
fn a_name_that_can_go_on_fades_in_until_the_next_letter() {
    let mut session = session();
    session.press("p");
    let entry = Entry {
        label: "push".into(),
        detail: String::new(),
        filter: "push".into(),
        range: 0..1,
        text: "push".into(),
        stops: Vec::new(),
    };
    session.answer(Ok(Answer::Entries { list: 1, entries: vec![entry] }));
    assert!(moves(&mut session).list.is_some());
    let screen = press(&mut session, "u");
    assert!(screen.list.is_some() && screen.moves.list.is_none());
}

#[test]
fn a_page_moves_the_text_and_the_way_back_is_the_same() {
    let mut session = session();
    session.press("down down");
    let mut seen = |keys: &str| {
        let rows = press(&mut session, keys).rows;
        let cursor = rows.iter().find(|row| row.is_current).unwrap().line;
        (rows[0].line, cursor)
    };
    // A page keeps two lines in sight, and the cursor stays in its row.
    assert_eq!(seen("C-g"), (1, 3));
    assert_eq!(seen("C-v"), (19, 21));
    assert_eq!(seen("C-v"), (37, 39));
    assert_eq!(seen("M-v"), (19, 21));
    assert_eq!(seen("M-v"), (1, 3));
    // Without more lines to show, only the cursor goes to the edge of the text.
    assert_eq!(seen("M-v"), (1, 1));
    seen("M->");
    assert_eq!(seen("up"), (81, 99));
    assert_eq!(seen("C-v"), (81, 100));
    assert_eq!(seen("M-v"), (63, 82));
}

#[test]
fn a_page_in_a_short_file_goes_to_its_end() {
    let mut session = Session::with("one\ntwo\nthree");
    session.editor.set_size(20, 40);
    screen(&mut session);
    let place = |screen: Screen| (screen.rows[0].line, screen.mode.place);
    assert_eq!(place(press(&mut session, "C-v")), (1, Some((3, 1))));
    assert_eq!(place(press(&mut session, "M-v")), (1, Some((1, 1))));
}
