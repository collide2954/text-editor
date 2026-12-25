#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

use text_editor_protocol::{
    Answer, Call, Event, FileId, Grid, Hue, Language, Problem, Reply, Run, TerminalId,
};
use text_editor_window::{Editor, Effect};

const FILE: FileId = FileId(0);
const TERMINAL: TerminalId = TerminalId(0);

struct Session {
    editor: Editor,
    last: u64,
}

impl Session {
    fn new(text: &str) -> Self {
        let mut session = Self { editor: Editor::default(), last: 0 };
        session.editor.set_size(20, 80);
        let effects = session.editor.open("/a.rs");
        session.calls(effects);
        session.answer(Ok(Answer::Opened { file: FILE, path: "/a.rs".into(), text: text.into() }));
        session
    }

    fn with_terminal() -> Self {
        let mut session = Self::new("text");
        session.press("C-x t");
        session.answer(Ok(Answer::Terminal { terminal: TERMINAL }));
        session
    }

    fn calls(&mut self, effects: Vec<Effect>) -> Vec<Call> {
        let calls = effects.into_iter().filter_map(|effect| match effect {
            Effect::Send(request) => {
                self.last = request.id;
                Some(request.call)
            }
            _ => None,
        });
        calls.collect()
    }

    fn press(&mut self, keys: &str) -> Vec<Call> {
        let press = |key: &str| self.editor.press(key.parse().unwrap());
        let effects = keys.split(' ').flat_map(press).collect();
        self.calls(effects)
    }

    fn answer(&mut self, result: Result<Answer, Problem>) {
        self.editor.receive(Reply { id: self.last, result });
    }

    fn typed(&mut self, keys: &str) -> String {
        let bytes = self.press(keys).into_iter().flat_map(|call| match call {
            Call::Type { terminal: TERMINAL, bytes } => bytes,
            other => panic!("{other:?}"),
        });
        String::from_utf8(bytes.collect()).unwrap()
    }
}

#[test]
fn a_saved_file_is_staged() {
    let mut session = Session::new("");
    assert_eq!(session.press("C-x v a"), [Call::Stage { file: FILE }]);
    session.answer(Ok(Answer::Done));
    assert_eq!(session.editor.message(), "Staged a.rs");
    session.press("x");
    assert_eq!(session.press("C-x v a"), []);
    assert_eq!(session.editor.message(), "Save a.rs first");
}

#[test]
fn a_commit_asks_for_its_message() {
    let mut session = Session::new("");
    session.press("C-x v c");
    assert_eq!(session.editor.prompt().unwrap().label, "Commit message: ");
    let calls = session.press("A d d RET");
    assert_eq!(calls, [Call::Commit { file: FILE, message: "Add".into() }]);
    session.answer(Ok(Answer::Committed { summary: "1234567 Add".into() }));
    assert_eq!(session.editor.message(), "Committed 1234567 Add");
}

#[test]
fn a_terminal_opens_below_the_file_and_takes_the_keys() {
    let mut session = Session::new("text");
    assert_eq!(session.editor.screen(20, 70).terminal, None);
    let start = Call::StartTerminal { file: Some(FILE), rows: 8, cells: 80 };
    assert_eq!(session.press("C-x t"), [start]);
    session.answer(Ok(Answer::Terminal { terminal: TERMINAL }));
    assert_eq!(session.typed("l s RET C-c M-b DEL"), "ls\r\u{3}\u{1b}b\u{7f}");
    let screen = session.editor.screen(20, 70);
    let terminal = screen.terminal.unwrap();
    assert!(terminal.is_active && terminal.height == 8);
    assert_eq!(session.editor.document().text().to_string(), "text");
}

fn with_code(text: &str) -> Session {
    let mut session = Session::new(text);
    let language = Some(Language { name: "Python".into(), runs_code: true });
    session.editor.hear(Event::Language { file: FILE, language });
    session
}

#[test]
fn code_runs_in_a_terminal_behind_the_file() {
    let mut session = with_code("ab\ncd");
    let start = Call::StartTerminal { file: Some(FILE), rows: 8, cells: 80 };
    let run = |terminal, start, end| Call::Run { terminal, file: FILE, start, end };
    assert_eq!(session.press("C-RET"), [start, run(None, 0, 0)]);
    let opened =
        Reply { id: session.last - 1, result: Ok(Answer::Terminal { terminal: TERMINAL }) };
    session.editor.receive(opened);
    assert!(matches!(session.press("x").as_slice(), [Call::Edit { .. }, ..]));
    session.press("right S-down");
    assert_eq!(session.press("C-RET"), [run(Some(TERMINAL), 2, 6)]);
    session.answer(Err(Problem::PartOfCode));
    assert_eq!(session.editor.message(), "The line needs the ones after it, so select them too");
    let screen = session.editor.screen(20, 70);
    assert!(!screen.terminal.unwrap().is_active);
}

#[test]
fn a_shell_that_does_not_start_is_named_also_with_code() {
    let mut session = with_code("a");
    session.press("C-RET");
    let id = session.last;
    let failed = Err(Problem::System("no shell".into()));
    session.editor.receive(Reply { id: id - 1, result: failed });
    session.answer(Err(Problem::UnknownTerminal));
    assert_eq!(session.editor.message(), "no shell");
}

#[test]
fn a_file_that_no_plugin_runs_opens_no_terminal() {
    let mut session = Session::new("a");
    assert_eq!(session.press("C-RET"), []);
    assert_eq!(session.editor.message(), "No active plugin runs code");
    assert_eq!(session.editor.screen(20, 70).terminal, None);
    let language = Some(Language { name: "Rust".into(), runs_code: false });
    session.editor.hear(Event::Language { file: FILE, language });
    assert_eq!(session.press("C-RET"), []);
}

#[test]
fn keys_typed_before_the_shell_runs_are_kept() {
    let mut session = Session::new("");
    session.press("C-x t");
    assert_eq!(session.press("l s"), []);
    let effects = session
        .editor
        .receive(Reply { id: session.last, result: Ok(Answer::Terminal { terminal: TERMINAL }) });
    let calls = session.calls(effects);
    assert_eq!(calls, [Call::Type { terminal: TERMINAL, bytes: "ls".into() }]);
}

#[test]
fn the_editor_keeps_its_two_first_keys_in_a_terminal() {
    let mut session = Session::with_terminal();
    session.press("C-x o x");
    assert_eq!(session.editor.document().text().to_string(), "xtext");
    session.press("C-x o");
    assert_eq!(session.typed("x"), "x");
    session.press("M-x");
    assert!(session.editor.prompt().is_some());
}

#[test]
fn arrows_follow_what_the_program_wants() {
    let mut session = Session::with_terminal();
    assert_eq!(session.typed("up C-right"), "\u{1b}[A\u{1b}[1;5C");
    let grid = Grid { has_application_arrows: true, ..Grid::default() };
    session.editor.hear(Event::Terminal { terminal: TERMINAL, grid });
    assert_eq!(session.typed("up C-right"), "\u{1b}OA\u{1b}[1;5C");
}

#[test]
fn a_paste_into_a_terminal_has_the_marks_that_the_program_wants() {
    let mut session = Session::with_terminal();
    let grid = Grid { has_bracketed_paste: true, ..Grid::default() };
    session.editor.hear(Event::Terminal { terminal: TERMINAL, grid });
    assert_eq!(session.editor.press("C-S-v".parse().unwrap()), [Effect::Paste]);
    let effects = session.editor.paste("a\nb\u{1b}[201~");
    let calls = session.calls(effects);
    let bytes = "\u{1b}[200~a\rb[201~\u{1b}[201~".into();
    assert_eq!(calls, [Call::Type { terminal: TERMINAL, bytes }]);
}

#[test]
fn the_pane_shows_the_newest_picture_and_closes_with_its_shell() {
    let mut session = Session::with_terminal();
    let (fore, back) = (Hue::Text, Hue::Page);
    let run = Run { cell: 0, text: "$ ".into(), width: 2, fore, back, is_bold: false };
    let grid = Grid { rows: vec![vec![run]], cursor: Some((0, 2)), ..Grid::default() };
    session.editor.hear(Event::Terminal { terminal: TERMINAL, grid: grid.clone() });
    assert_eq!(session.editor.screen(20, 70).terminal.unwrap().grid, grid);
    session.editor.hear(Event::Ended { terminal: TERMINAL });
    assert_eq!(session.editor.screen(20, 70).terminal, None);
    session.press("x");
    assert_eq!(session.editor.document().text().to_string(), "xtext");
}

#[test]
fn a_new_size_reaches_the_terminal() {
    let mut session = Session::with_terminal();
    let effects = session.editor.set_size(30, 100);
    let calls = session.calls(effects);
    assert_eq!(calls, [Call::Resize { terminal: TERMINAL, rows: 12, cells: 100 }]);
    let effects = session.editor.set_size(30, 100);
    assert_eq!(session.calls(effects), []);
}
