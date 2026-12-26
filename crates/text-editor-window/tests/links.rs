#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod session;

use session::Session;
use text_editor_plugin::Manifest;
use text_editor_protocol::{
    Answer, Call, Event, FileId, Grid, Hue, Passage, Problem, Run, TerminalId,
};
use text_editor_window::{Contents, PluginNews};

const TERMINAL: TerminalId = TerminalId(0);
const LINES: [&str; 4] = ["$ go test", "    a_test.go:2: wrong", "    b_test.go:3:2: also", "FAIL"];

fn grid(lines: &[&str]) -> Grid {
    let run = |line: &&str| Run {
        cell: 0,
        text: (*line).to_owned(),
        width: line.len().try_into().unwrap(),
        fore: Hue::Text,
        back: Hue::Page,
        is_bold: false,
    };
    Grid { rows: lines.iter().map(|line| vec![run(line)]).collect(), ..Grid::default() }
}

fn show(session: &mut Session, lines: &[&str]) {
    session.editor.hear(Event::Terminal { terminal: TERMINAL, grid: grid(lines) });
}

/// An open file with the results of its tests below it.
fn with_results() -> Session {
    let mut session = Session::with("one\ntwo\nthree\n");
    session.press("C-x t");
    session.answer(Ok(Answer::Terminal { terminal: TERMINAL }));
    show(&mut session, &LINES);
    session.press("C-x o C-f");
    session.calls.clear();
    session
}

fn locate(path: &str) -> Call {
    Call::Locate { terminal: TERMINAL, path: path.into() }
}

fn click(session: &mut Session, row: usize, cell: usize) {
    let effects = session.editor.click_pane(Some((row, cell)));
    session.take(effects);
}

fn last(session: &Session) -> Option<&Call> {
    session.calls.last().map(|request| &request.call)
}

fn cursor(session: &Session) -> usize {
    session.editor.document().selections().primary().head
}

#[test]
fn a_click_on_a_link_opens_its_line_and_the_way_leads_back() {
    let mut session = with_results();
    click(&mut session, 2, 4);
    assert_eq!(last(&session), Some(&locate("b_test.go")));
    session.answer(Ok(Answer::Path("/b_test.go".into())));
    assert_eq!(last(&session), Some(&Call::Open { path: "/b_test.go".into() }));
    let (path, text) = ("/b_test.go".into(), "a\nb\n\tcd\n".into());
    session.answer(Ok(Answer::Opened { file: FileId(1), path, text }));
    assert_eq!((session.editor.name(), cursor(&session)), ("b_test.go", 5));
    assert!(!session.editor.screen(20, 80).terminal.unwrap().is_active);
    session.press("M-,");
    assert_eq!((session.editor.name(), cursor(&session)), ("a.rs", 1));
}

#[test]
fn a_link_to_an_open_file_needs_no_second_one() {
    let mut session = with_results();
    click(&mut session, 1, 10);
    assert_eq!(last(&session), Some(&locate("a_test.go")));
    session.answer(Ok(Answer::Path("/a.rs".into())));
    // The keys leave the terminal, where the user can have worked with Git.
    assert_eq!(last(&session), Some(&Call::Look));
    assert_eq!(cursor(&session), 4);
}

#[test]
fn a_click_on_a_mode_line_focuses_its_pane() {
    let mut session = with_results();
    let is_active = |session: &mut Session| {
        let screen = session.editor.screen(20, 80);
        assert_ne!(screen.mode.is_active, screen.terminal.as_ref().unwrap().is_active);
        screen.terminal.unwrap().is_active
    };
    session.editor.click_pane(None);
    assert!(is_active(&mut session));
    let effects = session.editor.click_mode();
    session.take(effects);
    assert!(!is_active(&mut session));
    // The keys leave the terminal, as after a click into the text. The cursor stays.
    assert_eq!((last(&session), cursor(&session)), (Some(&Call::Look), 1));
}

#[test]
fn a_click_beside_a_link_enters_the_terminal() {
    let mut session = with_results();
    for (row, cell) in [(0, 2), (1, 3), (1, 15), (2, 17), (9, 0)] {
        click(&mut session, row, cell);
        assert!(session.calls.iter().all(|request| !matches!(request.call, Call::Locate { .. })));
    }
    assert!(session.editor.screen(20, 80).terminal.unwrap().is_active);
}

#[test]
fn the_newest_link_opens_first_and_then_the_one_above() {
    let mut session = with_results();
    let mut next = || {
        session.press("M-g l");
        last(&session).cloned().unwrap()
    };
    assert_eq!([next(), next(), next()], ["b_test.go", "a_test.go", "b_test.go"].map(locate));
    show(&mut session, &["c.go:1: new", "d.go:1: newest"]);
    session.press("M-g l");
    assert_eq!(last(&session), Some(&locate("d.go")));
}

#[test]
fn a_missing_link_or_file_is_told() {
    let mut session = Session::with("");
    session.press("M-g l");
    assert_eq!(session.editor.message(), "No terminal is open");
    let mut session = with_results();
    click(&mut session, 1, 4);
    session.answer(Err(Problem::System("a_test.go is not there".into())));
    assert_eq!(session.editor.message(), "a_test.go is not there");
    show(&mut session, &["$"]);
    session.press("C-x o M-g l");
    assert_eq!(session.editor.message(), "No file and line in the terminal output");
}

#[test]
fn a_plugin_has_the_positions_in_the_errors_of_its_language() {
    const ERROR: &str = "  File \"/a b/c.py\", line 3, in d";
    let mut session = with_results();
    show(&mut session, &[ERROR]);
    session.press("M-g l");
    assert_eq!(session.editor.message(), "No file and line in the terminal output");
    let python =
        Manifest::read(include_str!("../../../plugins/languages/python/plugin.toml")).unwrap();
    let contents = Contents { manifests: vec![python], ..Contents::default() };
    let _ = session.editor.hear_plugins(PluginNews::Contents(contents));
    session.press("M-g l");
    assert_eq!(last(&session), Some(&locate("/a b/c.py")));
    session.press("C-x o C-x C-j");
    session.answer(Ok(Answer::Text(ERROR.into())));
    session.calls.clear();
    session.press("RET");
    assert_eq!(last(&session), Some(&locate("/a b/c.py")));
}

#[test]
fn a_text_over_the_terminal_hides_its_links() {
    let mut session = with_results();
    session.press("C-h .");
    let id = session.last(|call| matches!(call, Call::Describe { .. }));
    let text = vec![Passage { text: "b".into(), ..Passage::default() }];
    session.reply(id, Ok(Answer::Description { title: "a".into(), text }));
    session.calls.clear();
    click(&mut session, 1, 4);
    assert_eq!(last(&session), None);
}
