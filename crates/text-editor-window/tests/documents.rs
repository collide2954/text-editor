//! Tests of a plugin that follows the open files, and adds blocks, views and texts to them.
#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod session;

use proptest::prelude::*;
use text_editor_interface::{
    Block, BlockId, Button, ButtonIcon, Call as PluginCall, Document, DocumentEvent, DocumentId,
    DocumentPlace, FromPlugin, Line, Outcome, PictureId, Piece, Place, Problem, Project, RequestId,
    Strip, TextEdit, ToPlugin, Tone, View, ViewId,
};
use text_editor_plugin::{CodeCommand, Manifest};
use text_editor_protocol::{Answer, Call, Event, FileId, TerminalId};
use text_editor_window::{Code, Row, Screen, Tone as Style};

use session::Session;
use session::listing::listed;
use session::plugin::command;

const DOCUMENT: DocumentId = DocumentId(0);
const TABLE: ViewId = ViewId(1);

fn code() -> Code {
    let run = CodeCommand { files: true, ..command("notes-run", &[], &["C-c C-c", "C-c r"]) };
    Code {
        id: "notes".into(),
        name: "Notes".into(),
        rights: Vec::new(),
        files: vec!["rs".into(), "md".into()],
        edits: true,
        commands: vec![
            CodeCommand {
                name: "notes-check".into(),
                keys: Vec::new(),
                project: true,
                ..run.clone()
            },
            run,
            command("notes-go", &["table"], &["RET"]),
            command("notes", &[], &[]),
        ],
        buttons: Manifest::read(BUTTON).unwrap().buttons,
    }
}

/// A plugin with a button after each line that starts with `cell`, except in Markdown files.
const BUTTON: &str = "
id = 'notes'
name = 'Notes'
version = '1.0.0'
interface = '1'
[code]
wasm = 'notes.wasm'
files = ['rs', 'md']
[[command]]
name = 'notes-run'
help = 'Run the cell'
files = true
[[button]]
files = ['rs']
line = '^cell'
command = 'notes-run'
label = 'Run'
icon = 'start'
";

fn line(text: &str) -> Line {
    let piece = Piece { cell: 0, text: text.into(), tone: Tone::Plain };
    Line { pieces: vec![piece], ..Line::default() }
}

/// A block below the line that a position is in, which is also its ID.
fn block(position: u32, lines: &[&str]) -> Block {
    let lines = Some(lines.iter().map(|text| line(text)).collect());
    let id = BlockId(position.into());
    Block { id, position, lines, is_old: false, is_folded: false }
}

fn table(rows: &[&str]) -> View {
    View {
        id: TABLE,
        name: "*table*".into(),
        kind: "table".into(),
        status: "3 rows".into(),
        is_unfinished: false,
        lines: (1..).zip(rows).map(|(item, row)| Line { item: Some(item), ..line(row) }).collect(),
        input: None,
    }
}

/// An editor with the file `/a.rs` and the plugin.
struct Notes {
    session: Session,
    size: (usize, usize),
}

impl Notes {
    fn installed(text: &str) -> Self {
        let mut notes = Self { session: Session::with(text), size: (10, 40) };
        notes.session.install(code());
        notes.resize(10, 40);
        notes.told();
        notes
    }

    fn bottom(&mut self) -> String {
        self.draw().minibuffer()
    }

    /// The plugin after its first command.
    fn with(text: &str) -> Self {
        let mut notes = Self::installed(text);
        notes.session.press("C-c C-c");
        notes.session.answer(Ok(Answer::Done));
        notes.told();
        notes
    }

    /// Four lines of text, with a block of two rows below the second one.
    fn four() -> Self {
        let mut notes = Self::with("one\ntwo\nthree\nfour");
        notes.show(0, vec![block(4, &["a", "b"])]);
        notes
    }

    fn resize(&mut self, rows: usize, cells: usize) {
        self.size = (rows, cells);
        let effects = self.session.editor.set_size(rows, cells);
        self.session.take(effects);
        self.draw();
    }

    fn draw(&mut self) -> Screen {
        let screen = self.session.editor.screen(self.size.0, self.size.1);
        let effects = self.session.editor.after_screen();
        self.session.take(effects);
        screen
    }

    /// Presses the keys, and draws the window after each one.
    fn press(&mut self, keys: &str) {
        for key in keys.split(' ') {
            self.session.press(key);
            self.draw();
        }
    }

    fn tell(&mut self, message: &FromPlugin) {
        self.session.tell("notes", message);
    }

    fn show(&mut self, changes: u32, blocks: Vec<Block>) {
        self.tell(&FromPlugin::Blocks { document: DOCUMENT, changes, blocks });
    }

    /// The messages to the plugin since the last call.
    fn told(&mut self) -> Vec<ToPlugin> {
        self.session.told("notes")
    }

    fn events(&mut self) -> Vec<DocumentEvent> {
        let told = self.told().into_iter();
        let events = told.filter_map(|message| match message {
            ToPlugin::Document(event) => Some(event),
            _ => None,
        });
        events.collect()
    }

    /// The rows of the window, with `|` before those of a block.
    fn rows(&mut self) -> Vec<String> {
        rows(&self.draw())
    }

    fn head(&self) -> usize {
        self.session.editor.document().selections().primary().head
    }
}

fn rows(screen: &Screen) -> Vec<String> {
    let row = |row: &Row| format!("{}{}", if row.is_block { "|" } else { "" }, row.text());
    screen.rows.iter().map(row).collect()
}

fn opened(id: u64, path: &str, text: &str) -> DocumentEvent {
    let (id, path, text) = (DocumentId(id), path.into(), text.into());
    DocumentEvent::Opened(Document { id, path, text, is_saved: true })
}

const fn shown(document: Option<DocumentId>, width: u16) -> DocumentEvent {
    DocumentEvent::Shown { document, width }
}

fn edit(start: u32, end: u32, text: &str) -> TextEdit {
    TextEdit { start, end, text: text.into() }
}

#[test]
fn a_plugin_gets_the_files_that_it_names_before_its_first_command() {
    let mut notes = Notes::installed("one\ntwo");
    notes.session.open(FileId(1), "/b.md", "x");
    notes.session.open(FileId(2), "/c.txt", "secret");
    notes.session.open(FileId(3), "/.rs", "secret");
    notes.session.press("C-c C-c");
    assert_eq!(notes.session.editor.message(), "C-c C-c is undefined");
    notes.session.command("notes-run");
    let refusal = "This command does not work here, only in .rs and .md files";
    assert_eq!(notes.session.editor.message(), refusal);
    assert_eq!(notes.told(), []);

    notes.session.open(FileId(1), "/b.md", "x");
    notes.draw();
    notes.session.press("end C-c C-c");
    assert!(matches!(notes.session.calls.last().unwrap().call, Call::StartPlugin { .. }));
    notes.session.answer(Ok(Answer::Done));
    let place = DocumentPlace { document: DocumentId(1), position: 1 };
    let events = [
        ToPlugin::Document(opened(0, "/a.rs", "one\ntwo")),
        ToPlugin::Document(opened(1, "/b.md", "x")),
        ToPlugin::Document(shown(Some(DocumentId(1)), 40)),
        ToPlugin::RunAt { command: "notes-run".into(), place, project: None },
    ];
    assert_eq!(notes.told(), events);
}

#[test]
fn a_plugin_follows_the_changes_of_a_file() {
    let mut notes = Notes::with("one\ntwo");
    notes.draw();
    assert_eq!(notes.events(), [], "nothing has changed");
    notes.press("a down");
    let changed = |edits| DocumentEvent::Changed { document: DOCUMENT, edits };
    let saved = |is_saved| DocumentEvent::Saved { document: DOCUMENT, is_saved };
    assert_eq!(notes.events(), [changed(vec![edit(0, 0, "a")]), saved(false)]);
    // The plugin knows the text at the cursor when it gets a command.
    notes.session.press("b C-c C-c");
    let place = DocumentPlace { document: DOCUMENT, position: 7 };
    let messages = [
        ToPlugin::Document(changed(vec![edit(6, 6, "b")])),
        ToPlugin::RunAt { command: "notes-run".into(), place, project: None },
    ];
    assert_eq!(notes.told(), messages);
    notes.press("C-/ C-/");
    let events = notes.events();
    assert_eq!(events.last(), Some(&saved(true)));

    notes.resize(10, 60);
    assert_eq!(notes.events(), [shown(Some(DOCUMENT), 60)]);
    notes.session.open(FileId(2), "/c.txt", "x");
    notes.draw();
    assert_eq!(notes.events(), [shown(None, 60)]);
    notes.press("C-x k");
    assert_eq!(notes.events(), [shown(Some(DOCUMENT), 60)]);
    notes.press("C-x k");
    let events = notes.events();
    assert_eq!(events, [DocumentEvent::Closed { document: DOCUMENT }, shown(None, 60)]);
}

#[test]
fn the_keys_of_the_editor_win_in_a_file() {
    let mut notes = Notes::with("one");
    notes.session.press("C-c r");
    let runs = notes.told().iter().any(|message| matches!(message, ToPlugin::RunAt { .. }));
    assert!(!runs, "C-c r is a command of the editor");
}

#[test]
fn a_block_stands_below_its_line() {
    let mut notes = Notes::four();
    assert_eq!(notes.rows(), ["one", "two", "|a", "|b", "three", "four"]);
    let screen = notes.draw();
    let lines: Vec<_> = screen.rows.iter().map(|row| row.line).collect();
    assert_eq!(lines, [1, 2, 2, 2, 3, 4]);
    assert_eq!(notes.session.text(), "one\ntwo\nthree\nfour");

    // The editor has the lines already, and keeps those of another plugin or an unknown block out.
    let known = Block { lines: None, position: 0, ..block(4, &[]) };
    notes.show(0, vec![known, Block { lines: None, ..block(8, &[]) }]);
    assert_eq!(notes.rows(), ["one", "|a", "|b", "two", "three", "four"]);
    notes.show(0, vec![block(9, &["d"]), block(8, &["c"])]);
    assert_eq!(notes.rows(), ["one", "two", "three", "|c", "|d", "four"]);
    notes.show(0, Vec::new());
    assert_eq!(notes.rows(), ["one", "two", "three", "four"]);
}

#[test]
fn a_block_folds_and_turns_pale() {
    let mut notes = Notes::with("one\ntwo");
    let tones = [Tone::Plain, Tone::Wrong, Tone::Quiet, Tone::Head, Tone::Differs];
    let piece = |(cell, tone)| Piece { cell, text: "x".into(), tone };
    let line = Line { pieces: (0..).zip(tones).map(piece).collect(), ..Line::default() };
    let own = Block { lines: Some(vec![line; 3]), ..block(0, &[]) };
    let styles = |notes: &mut Notes| {
        let pieces = |row: &Row| row.pieces.iter().map(|piece| piece.tone).collect::<Vec<_>>();
        pieces(&notes.draw().rows[1])
    };
    notes.show(0, vec![own.clone()]);
    let expected = [Style::Plain, Style::Danger, Style::Quiet, Style::Head, Style::Differs];
    assert_eq!(styles(&mut notes), expected);
    let old = Block { lines: None, is_old: true, ..own };
    notes.show(0, vec![old.clone()]);
    assert_eq!(styles(&mut notes), [Style::Quiet; 5]);
    notes.show(0, vec![Block { is_folded: true, ..old }]);
    assert_eq!(notes.rows(), ["one", "|Folded, 3 lines", "two"]);
}

#[test]
fn a_picture_in_a_block_turns_pale() {
    let mut notes = Notes::with("one");
    let picture = PictureId(1);
    let pixels = [9, 8, 7, 255].repeat(4);
    notes.tell(&FromPlugin::Picture { picture, width: 2, height: 2, pixels });
    let strip = |row| Some(Strip { picture, cell: 0, width: 4, height: 2, row });
    let lines = [0, 1].map(|row| Line { strip: strip(row), ..line("a picture") });
    let own = Block { lines: Some(lines.to_vec()), ..block(0, &[]) };
    notes.show(0, vec![own.clone()]);
    let alpha = |notes: &mut Notes| {
        let screen = notes.draw();
        let [_, first, second] = &screen.rows[..] else { panic!() };
        assert_eq!((first.pictures[0].row, second.pictures[0].row), (0, 1));
        assert_eq!(rows(&screen)[1], "|", "the picture hides its text");
        first.pictures[0].picture.pixels()[3]
    };
    assert_eq!(alpha(&mut notes), 255);
    notes.show(0, vec![Block { lines: None, is_old: true, ..own }]);
    assert_eq!(alpha(&mut notes), 85);
}

#[test]
fn a_block_moves_with_its_line() {
    let mut notes = Notes::four();
    notes.press("RET");
    assert_eq!(notes.rows(), ["", "one", "two", "|a", "|b", "three", "four"]);
    // A line keeps its block after a line break before it.
    notes.press("down home RET");
    let moved = ["", "one", "", "two", "|a", "|b", "three", "four"];
    assert_eq!(notes.rows(), moved);
    // The plugin has sent this before it got the two changes.
    notes.show(0, vec![block(4, &["c"])]);
    let moved = ["", "one", "", "two", "|c", "three", "four"];
    assert_eq!(notes.rows(), moved);
    notes.show(1, vec![block(1, &["d"])]);
    let moved = ["", "one", "|d", "", "two", "three", "four"];
    assert_eq!(notes.rows(), moved);
    // It cannot know a change that did not happen.
    notes.show(9, Vec::new());
    assert_eq!(notes.rows(), moved);
}

#[test]
fn the_cursor_stays_on_the_screen_when_blocks_take_its_rows() {
    let mut notes = Notes::with("one\ntwo\nthree\nfour");
    notes.resize(4, 40);
    notes.press("M->");
    notes.show(0, vec![block(4, &["a", "b"])]);
    let screen = notes.draw();
    assert_eq!(rows(&screen), ["|a", "|b", "three", "four"]);
    assert!(screen.rows[3].is_current);
    notes.press("up up");
    assert_eq!(notes.rows(), ["two", "|a", "|b", "three"]);
}

#[test]
fn the_wheel_goes_through_a_block_row_by_row() {
    let mut notes = Notes::four();
    notes.resize(3, 40);
    let mut first = |lines| {
        notes.session.editor.scroll(lines);
        notes.rows()[0].clone()
    };
    assert_eq!([1, 1, 1, 1].map(&mut first), ["two", "|a", "|b", "three"]);
    assert_eq!([-1, -1, -1, 99].map(&mut first), ["|b", "|a", "two", "four"]);
}

#[test]
fn a_click_finds_the_line_below_a_block() {
    let mut notes = Notes::four();
    notes.draw();
    let mut click = |row, cell| {
        notes.session.editor.click(row, cell, false);
        notes.head()
    };
    assert_eq!(click(4, 2), 10);
    // A click on a block moves the cursor to the end of the line above it.
    assert_eq!(click(2, 1), 7);
    assert_eq!(click(1, 1), 5);
    assert_eq!(click(9, 0), 18);
}

#[test]
fn a_page_goes_as_far_as_the_rows() {
    let mut notes = Notes::with(&"x\n".repeat(50));
    notes.resize(12, 40);
    notes.show(0, vec![block(6, &["r"; 20])]);
    notes.draw();
    let mut line = |keys: &str| {
        notes.press(keys);
        notes.session.editor.document().text().place(notes.head()).line
    };
    // Ten rows below line 1 is the block of line 4, so the cursor moves to the line after it.
    assert_eq!(line("next"), 4);
    assert_eq!(line("next"), 14);
    assert_eq!(line("prior"), 4);
}

#[test]
fn a_long_line_of_a_block_is_cut_and_does_not_move_sideways() {
    let mut notes = Notes::with(&format!("{}\nb", "0123456789".repeat(3)));
    notes.resize(5, 20);
    notes.show(0, vec![block(0, &["abcdefghijklmnopqrstuvwxyz", "a b"])]);
    notes.press("end");
    let screen = notes.draw();
    assert_eq!(rows(&screen)[1..3], ["|abcdefghijklmnopqrst", "|a b"]);
    assert_eq!(screen.rows[1].fringe.is_cut, [false, true]);
}

#[test]
fn a_new_block_comes_onto_the_screen() {
    let mut notes = Notes::with(&"x\n".repeat(20));
    notes.resize(5, 40);
    notes.press("down down down C-c C-c");
    let reveal = FromPlugin::Reveal { document: DOCUMENT, block: BlockId(6) };
    notes.tell(&reveal);
    notes.show(0, vec![block(6, &["a", "b"])]);
    assert_eq!(notes.rows(), ["x", "x", "x", "|a", "|b"]);
    // The line with the cursor stays, also when the block is longer than the screen.
    notes.show(0, vec![block(6, &["a"; 20])]);
    let screen = notes.draw();
    assert_eq!(rows(&screen), ["x", "|a", "|a", "|a", "|a"]);
    assert!(screen.rows[0].is_current);
    // The user goes elsewhere, so the view stays.
    notes.press("up");
    notes.tell(&reveal);
    notes.show(0, vec![block(6, &["a", "b"])]);
    assert_eq!(notes.draw().rows[0].line, 3);
}

#[test]
fn the_cursor_keeps_its_row_when_a_block_above_it_grows() {
    let mut notes = Notes::with(&"x\n".repeat(20));
    notes.resize(8, 40);
    notes.press("next next up");
    let current = |notes: &mut Notes| {
        let screen = notes.draw();
        (screen.rows.iter().position(|row| row.is_current), screen.top)
    };
    let (row, top) = current(&mut notes);
    for height in [3, 30, 1] {
        notes.show(0, vec![block(2, &vec!["a"; height])]);
        assert_eq!(current(&mut notes), (row, top + height));
    }
    // The first visible line keeps its row if the cursor is not visible.
    notes.session.editor.scroll(-99);
    notes.session.editor.scroll(3);
    let screen = notes.draw();
    assert_eq!((screen.rows[0].line, screen.top), (3, 3));
    notes.show(0, vec![block(2, &["a"; 5])]);
    let screen = notes.draw();
    assert_eq!((screen.rows[0].line, screen.top), (3, 7));
}

#[test]
fn the_mode_line_has_the_texts_of_a_plugin() {
    let mut notes = Notes::with("one");
    let mut mode = |state: &str, note: &str| {
        let (state, note) = (state.into(), note.into());
        notes.tell(&FromPlugin::DocumentStatus { document: DOCUMENT, state, note });
        notes.draw().mode.to_string()
    };
    let plain = mode("", "");
    assert!(plain.contains("(Text)"), "{plain}");
    let runs = mode("run", "2 outdated");
    assert!(runs.contains("(Text:run)") && runs.contains("2 outdated"), "{runs}");
    assert_eq!(mode("", ""), plain);
}

#[test]
fn running_code_is_not_stopped_without_a_question() {
    let mut notes = Notes::with("one");
    let run = |state: &str| FromPlugin::DocumentStatus {
        document: DOCUMENT,
        state: state.into(),
        note: String::new(),
    };
    notes.tell(&run("run"));
    notes.press("C-x C-c");
    assert_eq!(notes.bottom(), "Code in a.rs is running. Quit anyway? (y/n) ");
    notes.press("n C-x k");
    assert_eq!(notes.bottom(), "Code in a.rs is running. Stop it? (y/n) ");
    notes.press("n");
    assert_eq!(notes.session.editor.name(), "a.rs");
    // The unsaved text has a question of its own.
    notes.press("x C-x k y");
    assert!(notes.bottom().starts_with("a.rs is not saved. "), "{}", notes.bottom());
    notes.press("n C-x C-c y");
    assert_eq!(notes.bottom(), "Code in a.rs is running. Quit anyway? (y/n) ");
    notes.press("n C-/");
    notes.tell(&run(""));
    notes.press("C-x k");
    assert_eq!(notes.session.editor.name(), "", "the file is closed");
}

#[test]
fn a_plugin_goes_to_a_place_in_a_file() {
    let mut notes = Notes::with("one\ntwo\nthree");
    let go = |changes, position| FromPlugin::GoIn { document: DOCUMENT, changes, position };
    notes.session.open(FileId(1), "/b.txt", "x");
    notes.press("end");
    notes.tell(&go(0, 8));
    assert_eq!(notes.session.editor.name(), "b.txt", "the plugin did not get a command");
    notes.session.command("notes");
    notes.tell(&go(0, 8));
    assert_eq!((notes.session.editor.name(), notes.head()), ("a.rs", 8));
    notes.press("M-,");
    assert_eq!((notes.session.editor.name(), notes.head()), ("b.txt", 1));
}

#[test]
fn a_plugin_edits_a_file_only_after_a_command() {
    let mut notes = Notes::with("one two");
    let replace = |changes, start, end, text: &str| FromPlugin::Replace {
        document: DOCUMENT,
        changes,
        start,
        end,
        text: text.into(),
    };
    // Another key ends the time in which the plugin can edit.
    notes.press("C-e");
    notes.tell(&replace(0, 0, 3, "1"));
    assert_eq!(notes.session.text(), "one two", "the plugin did not get a command");

    notes.press("C-c C-c");
    notes.tell(&replace(0, 4, 7, "a\r\nb"));
    assert_eq!((notes.session.text(), notes.head()), ("one a\nb".into(), 7));
    notes.draw();
    notes.tell(&replace(1, 7, 7, "!"));
    assert_eq!((notes.session.text(), notes.head()), ("one a\nb!".into(), 8));
    notes.press("C-z");
    assert_eq!(notes.session.text(), "one a\nb");
    notes.press("C-z");
    assert_eq!(notes.session.text(), "one two");

    // The plugin counts the changes that it has received, and does not have the last one yet.
    notes.press("C-c C-c");
    for (start, end) in [(5, 4), (0, 100), (u32::MAX, u32::MAX)] {
        notes.tell(&replace(4, start, end, "wrong"));
    }
    assert_eq!(notes.session.text(), "one two");
    notes.tell(&replace(3, 0, 3, "old"));
    assert_eq!(notes.session.text(), "one two");
    let message = notes.session.editor.message().to_owned();
    assert_eq!(message, "The text has changed, so Notes did not edit it");
}

#[test]
fn a_plugin_edits_another_open_file() {
    let mut notes = Notes::with("one");
    notes.session.open(FileId(1), "/b.txt", "x");
    notes.session.command("notes");
    let text = "two".to_owned();
    notes.tell(&FromPlugin::Replace { document: DOCUMENT, changes: 0, start: 3, end: 3, text });
    assert_eq!(notes.session.editor.name(), "b.txt");
    assert_eq!(notes.session.editor.message(), "Notes has changed a.rs");
    notes.session.command("notes");
    notes.press("C-x C-s");
    assert_eq!(notes.session.text(), "x");
}

#[test]
fn a_plugin_without_the_permission_edits_nothing() {
    let mut notes = Notes::with("one");
    let code = Code { edits: false, ..code() };
    notes.session.install(code);
    notes.press("C-c C-c");
    let text = "two".to_owned();
    notes.tell(&FromPlugin::Replace { document: DOCUMENT, changes: 0, start: 0, end: 3, text });
    assert_eq!(notes.session.text(), "one");
}

#[test]
fn a_view_opens_below_the_file() {
    let mut notes = Notes::with("one\ntwo");
    notes.resize(20, 40);
    notes.told();
    notes.tell(&FromPlugin::OpenBelow(table(&["a", "b", "c"])));
    assert!(notes.draw().documentation.is_none());
    notes.tell(&FromPlugin::Peek { view: TABLE });
    let screen = notes.draw();
    let pane = screen.documentation.unwrap();
    assert_eq!(pane.lines(), ["a", "b", "c"]);
    assert_eq!((pane.mode.name.as_str(), pane.mode.language.as_str()), ("*table*", "3 rows"));
    assert!(!pane.mode.is_active && screen.mode.is_active);
    let part = |is_read| ToPlugin::Shown { view: TABLE, first: 0, end: 3, is_read, changes: 0 };
    assert_eq!(notes.told(), [part(false)]);

    // The keys of the file still go to the file, also if the plugin shows the view without a command.
    notes.press("x");
    notes.tell(&FromPlugin::Show { view: TABLE });
    notes.press("y");
    assert_eq!(notes.session.text(), "xyone\ntwo");
    notes.session.command("notes");
    notes.told();
    notes.tell(&FromPlugin::Show { view: TABLE });
    notes.press("down RET");
    let place = Place { view: TABLE, line: 1, item: Some(2), input: None, cursor: None };
    let run = ToPlugin::Run { command: "notes-go".into(), place: Some(place) };
    assert_eq!(notes.told(), [part(true), run]);
    notes.press("C-c C-c");
    let told = notes.told();
    assert!(matches!(&told[..], [ToPlugin::RunAt { .. }]), "a command for the file: {told:?}");
    notes.press("x");
    assert!(notes.session.editor.message().starts_with("Press q to close this pane"));

    notes.press("q");
    assert!(notes.draw().documentation.is_none());
    let gone = ToPlugin::Shown { view: TABLE, first: 0, end: 0, is_read: false, changes: 0 };
    assert_eq!(notes.told(), [gone]);
    // The view stays a buffer, until the user closes it.
    notes.session.press("C-x b");
    notes.session.write("*table*");
    notes.press("RET C-x k");
    assert_eq!(notes.told().last(), Some(&ToPlugin::Closed { view: TABLE }));
    notes.tell(&FromPlugin::Show { view: TABLE });
    assert!(notes.draw().documentation.is_none());
}

#[test]
fn the_cursor_of_a_view_below_stays_at_its_item() {
    let mut notes = Notes::with("one");
    notes.resize(20, 40);
    notes.tell(&FromPlugin::OpenBelow(table(&["a", "b", "c"])));
    notes.tell(&FromPlugin::Show { view: TABLE });
    notes.press("down down");
    let lines = vec![line("title"), line("----")];
    notes.tell(&FromPlugin::Change { view: TABLE, first: 0, end: 0, lines });
    let cursor = |notes: &mut Notes| {
        let pane = notes.draw().documentation.unwrap();
        (pane.rows.iter().position(|row| row.is_current), pane.lines().join(" "))
    };
    assert_eq!(cursor(&mut notes), (Some(4), "title ---- a b c".to_owned()));
    // A plugin can go to the end of something long first, and then to its start.
    let lines = (0..50).map(|number| line(&number.to_string())).collect();
    notes.tell(&FromPlugin::Change { view: TABLE, first: 0, end: 5, lines });
    notes.tell(&FromPlugin::Go { view: TABLE, line: 24, cell: 0 });
    notes.tell(&FromPlugin::Go { view: TABLE, line: 20, cell: 1 });
    let pane = notes.draw().documentation.unwrap();
    assert_eq!(pane.lines().last().unwrap(), "24");
    assert!(pane.rows[pane.height - 5].is_current);
    notes.tell(&FromPlugin::Point { view: TABLE, line: 22, cell: 0 });
    let pane = notes.draw().documentation.unwrap();
    assert!(pane.rows[pane.height - 3].is_current, "no line moves");
    // A change of an unknown line ends the plugin, and everything of it closes.
    notes.show(0, vec![block(0, &["a"])]);
    let lines = Vec::new();
    notes.tell(&FromPlugin::Change { view: TABLE, first: 60, end: 61, lines });
    let screen = notes.draw();
    assert!(screen.documentation.is_none());
    assert_eq!(rows(&screen), ["one"]);
}

#[test]
fn a_wide_view_below_scrolls_sideways() {
    let mut notes = Notes::with("one");
    notes.resize(20, 10);
    notes.tell(&FromPlugin::OpenBelow(table(&["0123456789abcdef"])));
    notes.tell(&FromPlugin::Show { view: TABLE });
    let row = |notes: &mut Notes| notes.draw().documentation.unwrap().rows[0].clone();
    let first = row(&mut notes);
    assert_eq!((first.text().as_str(), first.fringe.is_cut), ("0123456789", [false, true]));
    notes.press("end");
    let last = row(&mut notes);
    assert_eq!((last.text().as_str(), last.fringe.is_cut), ("789abcdef", [true, false]));
}

#[test]
fn a_view_has_pictures_beside_each_other() {
    let mut notes = Notes::with("one");
    notes.resize(20, 40);
    let picture = PictureId(1);
    notes.tell(&FromPlugin::Picture { picture, width: 1, height: 1, pixels: vec![9; 4] });
    notes.tell(&FromPlugin::OpenBelow(table(&["a", "b"])));
    let strip = |cell| Strip { picture, cell, width: 2, height: 1, row: 0 };
    let strips = vec![(0, strip(4)), (0, strip(10)), (0, Strip { row: 1, ..strip(20) })];
    notes.tell(&FromPlugin::Strips { view: TABLE, strips });
    notes.tell(&FromPlugin::Peek { view: TABLE });
    let cells = |notes: &mut Notes| {
        let pane = notes.draw().documentation.unwrap();
        pane.rows[0].pictures.iter().map(|picture| picture.cell).collect::<Vec<_>>()
    };
    assert_eq!(cells(&mut notes), [4, 10]);
    notes.tell(&FromPlugin::Change { view: TABLE, first: 1, end: 2, lines: Vec::new() });
    assert_eq!(cells(&mut notes), [0; 0]);
}

#[test]
fn a_plugin_does_not_take_the_pane_from_the_user() {
    let mut notes = Notes::with("one");
    notes.resize(20, 40);
    notes.tell(&FromPlugin::OpenBelow(table(&["a"])));
    notes.session.press("C-x t");
    notes.session.answer(Ok(Answer::Terminal { terminal: TerminalId(0) }));
    notes.tell(&FromPlugin::Peek { view: TABLE });
    assert!(notes.draw().documentation.is_none());
    notes.press("C-x o");
    notes.tell(&FromPlugin::Peek { view: TABLE });
    assert!(notes.draw().documentation.is_some());
}

#[test]
fn a_command_in_a_file_can_have_its_project() {
    let mut notes = Notes::with("one\ntwo");
    notes.press("C-n x");
    notes.told();
    notes.session.command("notes-check");
    let ask = Call::ProjectFor { plugin: "notes".into(), path: "/a.rs".into() };
    assert_eq!(notes.session.calls.last().unwrap().call, ask, "the file is not saved");
    let id = notes.session.calls.last().unwrap().id;
    // The user continues to write before the answer.
    notes.press("C-a y M->");
    let (folder, path, environment) = ("/".into(), "/a.rs".into(), Some("/.venv".into()));
    notes.session.reply(id, Ok(Answer::Project { folder, path, environment }));
    let runs = notes.told().into_iter().filter_map(|message| match message {
        ToPlugin::RunAt { command, place, project } => Some((command, place.position, project)),
        _ => None,
    });
    let (folder, path, environment) = ("/".into(), "/a.rs".into(), Some("/.venv".into()));
    let project = Project { folder, path, environment };
    let position = 6;
    assert_eq!(runs.collect::<Vec<_>>(), [("notes-check".into(), position, Some(project))]);
}

proptest! {
    #[test]
    fn the_cursor_is_where_the_screen_shows_it(
        heights in prop::collection::vec(0usize..6, 1..12),
        steps in prop::collection::vec((0usize..6, -7isize..7), 1..30),
        height in 1usize..9,
    ) {
        let mut notes = Notes::with(&vec!["ab"; heights.len()].join("\n"));
        notes.resize(height, 40);
        let blocks = (0..).step_by(3).zip(&heights);
        notes.show(0, blocks.map(|(position, height)| block(position, &vec!["r"; *height])).collect());
        for (step, lines) in steps {
            match step {
                0 => notes.session.press("down"),
                1 => notes.session.press("up"),
                2 => notes.session.press("next"),
                3 => notes.session.press("prior"),
                4 => notes.session.press("M->"),
                _ => notes.session.editor.scroll(lines),
            }
            let screen = notes.draw();
            // The rows are a part of all rows, in the same order.
            let all = heights.iter().enumerate();
            let all = all.flat_map(|(line, height)| (0..=*height).map(move |row| (line + 1, row > 0)));
            let all: Vec<_> = all.collect();
            let shown: Vec<_> = screen.rows.iter().map(|row| (row.line, row.is_block)).collect();
            prop_assert!(!shown.is_empty());
            prop_assert_eq!(&all[screen.top..screen.top + shown.len()], &shown[..]);
            let current = screen.rows.iter().position(|row| row.is_current);
            if step < 5 {
                let row = current.unwrap();
                let head = notes.head();
                notes.session.editor.click(row, screen.rows[row].cursors[0], false);
                prop_assert_eq!(notes.head(), head);
            }
        }
    }
}

/// The buttons in the window, each with its row, its cell and its label.
fn buttons(notes: &mut Notes) -> Vec<(usize, usize, String)> {
    let rows = notes.draw().rows.into_iter().enumerate();
    rows.filter_map(|(at, row)| row.button.map(|own| (at, own.cell, own.label))).collect()
}

/// A button from the running plugin.
fn button(position: u32, label: &str, command: Option<&str>) -> Button {
    let command = command.map(str::to_owned);
    Button { position, command, label: label.into(), icon: Some(ButtonIcon::Stop) }
}

#[test]
fn a_button_from_the_manifest_stands_after_its_line() {
    let mut notes = Notes::installed("cell 1\na\n  cell\ncell\tb");
    assert_eq!(buttons(&mut notes), [(0, 8, "Run".into()), (3, 11, "Run".into())]);
    // The code of the plugin has not started.
    assert_eq!(notes.told(), []);
    notes.press("right right right");
    assert_eq!(buttons(&mut notes).len(), 2, "the cursor changes nothing");
    notes.press("x");
    assert_eq!(buttons(&mut notes), [(3, 11, "Run".into())]);

    notes.session.open(FileId(1), "/b.md", "cell");
    assert_eq!(buttons(&mut notes), []);
}

#[test]
fn a_long_line_has_its_button_at_the_right_edge() {
    let mut notes = Notes::installed(&format!("cell {}", "a".repeat(100)));
    let button = notes.draw().rows[0].button.clone().unwrap();
    assert_eq!(button.cell + button.cells(), 40);
    assert_eq!(button.cells(), "[> Run]".len());
}

#[test]
fn a_click_on_a_button_runs_its_command_at_the_end_of_the_line() {
    let run = |position| {
        let place = DocumentPlace { document: DOCUMENT, position };
        ToPlugin::RunAt { command: "notes-run".into(), place, project: None }
    };
    let mut notes = Notes::with("cell 1\na\ncell 2\nb");
    notes.show(0, vec![block(7, &["a", "b"])]);
    notes.draw();
    let mut click = |row| {
        let effects = notes.session.editor.click_button(row);
        notes.session.take(effects);
        (notes.head(), notes.told())
    };
    assert_eq!(click(0), (6, vec![run(6)]));
    // The block takes two rows.
    assert_eq!(click(4), (15, vec![run(15)]));
    // Not one of the other rows has a button.
    assert_eq!([click(1), click(2), click(5), click(9)], [(); 4].map(|()| (15, Vec::new())));

    // During a prompt, the click only moves the cursor.
    notes.press("M-x");
    let effects = notes.session.editor.click_button(0);
    notes.session.take(effects);
    assert_eq!((notes.head(), notes.told()), (6, Vec::new()));
    assert!(notes.session.editor.prompt().is_some());
}

#[test]
fn a_wrapped_line_has_its_block_and_its_button_after_the_last_row() {
    let first = format!("cell {}", "word ".repeat(9).trim_end());
    let mut notes = Notes::with(&format!("{first}\ntwo"));
    notes.session.press("M-x");
    notes.session.write("wrap-lines");
    notes.press("RET");
    notes.show(0, vec![block(7, &["a", "b"])]);
    let shown = ["cell word word word word word word word", "word word", "|a", "|b", "two"];
    let rows: Vec<_> = notes.rows().iter().map(|row| row.trim_end().to_owned()).collect();
    assert_eq!(rows, shown);
    assert_eq!(buttons(&mut notes), [(1, 11, "Run".into())]);
    for (row, head) in [(0, 0), (1, first.len())] {
        let effects = notes.session.editor.click_button(row);
        notes.session.take(effects);
        assert_eq!(notes.head(), head);
    }
    // The cursor goes over the block, and a row of the block belongs to the end of the line.
    notes.press("C-n");
    assert_eq!(notes.head(), first.len() + 4);
    notes.press("C-p C-a");
    assert_eq!(notes.head(), first.len() - "word word".len());
    let effects = notes.session.editor.click(3, 0, false);
    notes.session.take(effects);
    assert_eq!(notes.head(), first.len());
}

#[test]
fn a_click_starts_the_plugin() {
    let mut notes = Notes::installed("cell");
    let effects = notes.session.editor.click_button(0);
    notes.session.take(effects);
    assert!(matches!(notes.session.calls.last().unwrap().call, Call::StartPlugin { .. }));
}

#[test]
fn the_plugin_replaces_a_button_until_it_ends() {
    let mut notes = Notes::with("cell 1\na\ncell 2");
    let show = |notes: &mut Notes, changes, buttons| {
        notes.tell(&FromPlugin::Buttons { document: DOCUMENT, changes, buttons });
    };
    show(&mut notes, 0, vec![button(3, "Stop", Some("notes-check")), button(8, "Waiting", None)]);
    let shown = |labels: [(usize, usize, &str); 3]| {
        labels.map(|(row, cell, label)| (row, cell, label.to_owned()))
    };
    assert_eq!(buttons(&mut notes), shown([(0, 8, "Stop"), (1, 3, "Waiting"), (2, 8, "Run")]));

    // The buttons move with their lines, also if the plugin has not received the change yet.
    notes.press("RET");
    assert_eq!(buttons(&mut notes), shown([(1, 8, "Stop"), (2, 3, "Waiting"), (3, 8, "Run")]));
    show(&mut notes, 0, vec![button(3, "Stop", Some("notes-check")), button(8, "Waiting", None)]);
    assert_eq!(buttons(&mut notes), shown([(1, 8, "Stop"), (2, 3, "Waiting"), (3, 8, "Run")]));

    // A state has no command.
    notes.told();
    let effects = notes.session.editor.click_button(2);
    notes.session.take(effects);
    assert_eq!((notes.head(), notes.told()), (9, Vec::new()));

    show(&mut notes, 1, vec![button(1, &"long ".repeat(9), None), button(99, "\u{202e}b", None)]);
    let found = buttons(&mut notes);
    assert!(found[0].2.chars().count() <= 16, "{found:?}");
    assert_eq!(found[1], (3, 8, "b".into()));

    let reason = "Notes has stopped".to_owned();
    notes.session.hear(Event::PluginEnded { plugin: "notes".into(), reason });
    assert_eq!(buttons(&mut notes), [(1, 8, "Run".into()), (3, 8, "Run".into())]);
}

#[test]
fn a_file_opens_behind_the_visible_one_for_a_plugin() {
    let mut notes = Notes::with("one");
    let request = RequestId(5);
    let open = |path: &str| {
        let call = PluginCall::OpenDocument { path: path.into() };
        FromPlugin::Call { request, call }
    };
    let replied = |result| ToPlugin::Replied { request, result };
    let failed = |reason: &str| replied(Err(Problem::Failed(reason.into())));
    let sent = |notes: &Notes| {
        let calls = notes.session.calls.iter();
        calls.filter(|request| matches!(request.call, Call::Open { .. })).count()
    };

    notes.session.press("C-c C-c");
    notes.told();
    notes.session.tell("notes", &open("/b.bib"));
    assert_eq!(notes.told(), [replied(Err(Problem::NotAllowed))]);
    assert_eq!(sent(&notes), 0);
    notes.session.tell("notes", &open("/b.md"));
    let answer = Answer::Opened { file: FileId(9), path: "/b.md".into(), text: "two".into() };
    notes.session.answer(Ok(answer));
    let document =
        Document { id: DocumentId(9), path: "/b.md".into(), text: "two".into(), is_saved: true };
    let opened = ToPlugin::Document(DocumentEvent::Opened(document));
    let done = replied(Ok(Outcome::Document(DocumentId(9))));
    assert_eq!(notes.told(), [opened, done.clone()]);
    assert_eq!(notes.session.text(), "one", "the visible file stays");

    // The file is open already.
    let count = sent(&notes);
    notes.session.tell("notes", &open("/b.md"));
    assert_eq!(notes.told(), [done]);
    assert_eq!(sent(&notes), count);

    notes.session.tell("notes", &open("/c.md"));
    notes.session.answer(Ok(listed("/c.md", Vec::new())));
    assert_eq!(notes.told(), [failed("This is not a file")]);
    notes.session.press("right");
    notes.told();
    notes.session.tell("notes", &open("/d.md"));
    assert_eq!(notes.told(), [failed("d.md did not open, because you pressed a key")]);
}

#[test]
fn a_new_text_in_a_file_behind_the_visible_one_starts_at_its_first_line() {
    let mut notes = Notes::with("one");
    notes.resize(10, 40);
    notes.session.press("C-c C-c");
    let call = PluginCall::OpenDocument { path: "/b.md".into() };
    notes.tell(&FromPlugin::Call { request: RequestId(5), call });
    let answer = Answer::Opened { file: FileId(9), path: "/b.md".into(), text: String::new() };
    notes.session.answer(Ok(answer));
    let (document, text) = (DocumentId(9), "a\nb\n".to_owned());
    notes.tell(&FromPlugin::Replace { document, changes: 0, start: 0, end: 0, text });
    notes.press("C-x b");
    notes.session.write("b.md");
    notes.press("RET");
    assert_eq!(notes.session.editor.name(), "b.md");
    assert_eq!(rows(&notes.draw())[..2], ["a", "b"]);
}
