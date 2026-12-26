//! Tests of the list above the minibuffer with the keys that can follow, with a list of messages
//! instead of the code of its plugin.
#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod session;

use proptest::prelude::*;
use text_editor_interface::{
    Binding, Block, BlockId, DocumentId, FromPlugin, Guide, Line, Pending, Piece, ToPlugin, Tone,
    View, ViewId, decode, encode,
};
use text_editor_plugin::CodeCommand;
use text_editor_protocol::{
    Answer, Call, Event, Grid, Hue, PluginVersion, Problem, Request, Run, TerminalId,
};
use text_editor_window::{Code, Command, Contents, DEFAULT_KEYS, PluginNews, Row, Screen};

use session::Session;
use session::listing::{items, listed};
use session::table::{TABLE, read};

/// The plugin with the list.
const KEYS: &str = "keys";
/// A plugin with a view.
const CHAT: &str = "chat";
const SIZE: (usize, usize) = (24, 60);

fn command(name: &str, views: &[&str], keys: &[&str]) -> CodeCommand {
    let own = |list: &[&str]| list.iter().map(|text| (*text).to_owned()).collect();
    let help = format!("Helps with {name}.");
    CodeCommand {
        name: name.into(),
        help,
        views: own(views),
        keys: own(keys),
        project: false,
        files: false,
    }
}

fn code(id: &str, commands: Vec<CodeCommand>) -> Code {
    Code {
        id: id.into(),
        name: id.to_uppercase(),
        rights: Vec::new(),
        files: Vec::new(),
        edits: false,
        commands,
        buttons: Vec::new(),
    }
}

fn plugins() -> Vec<Code> {
    let chat = [
        command("chat-send", &["room"], &["C-c C-c"]),
        command("chat-open", &[], &[]),
        command("chat-list", &["room"], &["C-c a C-l"]),
    ];
    let keys = command("keys-more", &["guide"], &["C-h n"]);
    vec![code(CHAT, chat.into()), code(KEYS, vec![keys])]
}

/// The news that these plugins are active, from packages whose checksums start with `first`.
fn active(plugins: Vec<Code>, first: u8) -> PluginNews {
    let version = |code: &Code| {
        let (mut sha256, version) = ([0; 32], "1.0.0".into());
        sha256[0] = first;
        PluginVersion { id: code.id.clone(), version, sha256, ..PluginVersion::default() }
    };
    PluginNews::Active {
        plugins: plugins.iter().map(version).collect(),
        contents: Contents { code: plugins, ..Contents::default() },
        message: String::new(),
    }
}

struct Window {
    session: Session,
    size: (usize, usize),
}

impl Window {
    fn with(plugins: Vec<Code>) -> Self {
        let lines: Vec<_> = (1..=100).map(|line| format!("line {line}")).collect();
        let mut session = Session::with(&lines.join("\n"));
        let effects = session.editor.hear_plugins(active(plugins, 0));
        session.take(effects);
        let effects = session.editor.set_size(SIZE.0, SIZE.1);
        session.take(effects);
        let mut window = Self { session, size: SIZE };
        window.draw();
        window.session.calls.clear();
        window
    }

    /// A window where the plugin with the list runs.
    fn new() -> Self {
        let mut window = Self::with(plugins());
        window.press("C-x");
        window.start(Ok(Answer::Done));
        window.press("C-g");
        window.session.calls.clear();
        window
    }

    fn draw(&mut self) -> Screen {
        let screen = self.session.editor.screen(self.size.0, self.size.1);
        let effects = self.session.editor.after_screen();
        self.session.take(effects);
        screen
    }

    /// Presses keys, and draws a frame after each one like the real window.
    fn press(&mut self, keys: &str) {
        for key in keys.split(' ') {
            self.session.press(key);
            self.draw();
        }
    }

    /// Answers the start of the plugin with the list.
    fn start(&mut self, result: Result<Answer, Problem>) {
        let is_start =
            |call: &Call| matches!(call, Call::StartPlugin { plugin, .. } if plugin == KEYS);
        let id = self.session.last(is_start);
        self.session.reply(id, result);
    }

    fn count(&self, is_wanted: impl Fn(&Call) -> bool) -> usize {
        self.session.calls.iter().filter(|request| is_wanted(&request.call)).count()
    }

    fn starts(&self) -> usize {
        self.count(|call| matches!(call, Call::StartPlugin { .. }))
    }

    /// The messages to the plugin with the list since the last call.
    fn told(&mut self) -> Vec<ToPlugin> {
        let calls = std::mem::take(&mut self.session.calls).into_iter();
        let told = calls.filter_map(|request| match request.call {
            Call::ToPlugin { plugin, message } if plugin == KEYS => Some(decode(&message).unwrap()),
            _ => None,
        });
        told.collect()
    }

    /// The last key sequence that the plugin knows.
    fn sequence(&mut self) -> Pending {
        match self.told().pop() {
            Some(ToPlugin::Pending(Some(pending))) => pending,
            other => panic!("{other:?}"),
        }
    }

    /// Presses keys, and returns the keys that can follow with their commands.
    fn next(&mut self, keys: &str) -> Vec<(String, String)> {
        self.press(keys);
        let next = self.sequence().next.into_iter();
        next.map(|Binding { keys, command, .. }| (keys, command)).collect()
    }

    fn hear(&mut self, event: Event) {
        let effects = self.session.editor.hear(event);
        self.session.take(effects);
    }

    fn tell(&mut self, plugin: &str, message: &FromPlugin) {
        let message = encode(message).unwrap();
        self.hear(Event::FromPlugin { plugin: plugin.into(), message });
    }

    fn guide(&mut self, number: u32, texts: &[&str]) {
        let line = |text: &&str| {
            let piece = Piece { cell: 0, text: (*text).into(), tone: Tone::Plain };
            Line { pieces: vec![piece], ..Line::default() }
        };
        let guide =
            Guide { number, lines: texts.iter().map(line).collect(), note: "1 of 2".into() };
        self.tell(KEYS, &FromPlugin::Guide(guide));
    }

    /// Presses keys, and shows a list for them.
    fn open(&mut self, keys: &str, texts: &[&str]) -> u32 {
        self.press(keys);
        let number = self.sequence().number;
        self.guide(number, texts);
        assert_eq!(self.list(), texts);
        number
    }

    /// The visible list.
    fn list(&mut self) -> Vec<String> {
        self.draw().guide.iter().map(text).collect()
    }

    /// Shows a view of the other plugin.
    fn enter_room(&mut self) {
        self.session.press("M-x");
        self.session.write("chat-open");
        self.press("RET");
        self.session.calls.clear();
        let view = View {
            id: ViewId(1),
            name: "Anna".into(),
            kind: "room".into(),
            status: String::new(),
            is_unfinished: false,
            lines: Vec::new(),
            input: None,
        };
        self.tell(CHAT, &FromPlugin::Open(view));
        self.tell(CHAT, &FromPlugin::Show { view: ViewId(1) });
        self.draw();
    }
}

fn text(row: &Row) -> String {
    row.pieces.iter().map(|piece| piece.text.as_str()).collect()
}

/// The first and the last visible line of the file.
fn lines(screen: &Screen) -> (usize, usize) {
    (screen.rows.first().unwrap().line, screen.rows.last().unwrap().line)
}

/// The usual keys that follow some others.
fn usual(start: &str) -> Vec<(String, String)> {
    let own = DEFAULT_KEYS.iter().filter_map(|(keys, command)| {
        let rest = keys.strip_prefix(start)?.strip_prefix(' ')?;
        Some((rest.to_owned(), command.name().to_owned()))
    });
    let mut own: Vec<_> = own.collect();
    own.sort();
    own
}

#[test]
fn a_plugin_learns_the_keys_that_can_follow() {
    let mut window = Window::new();
    for start in ["C-x", "C-c", "C-h", "M-g", "C-x p", "C-x v"] {
        assert_eq!(window.next(start), usual(start), "{start}");
        window.press("C-g");
    }
    window.press("C-x");
    let pending = window.sequence();
    assert_eq!((pending.keys.as_str(), pending.width, pending.lines), ("C-x", 60, 6));
    let save = pending.next.iter().find(|next| next.keys == "C-s").unwrap();
    assert_eq!(save.help, Command::Save.help());
    window.press("C-s");
    assert_eq!(window.told(), [ToPlugin::Pending(None)], "it does not learn the last key");
}

#[test]
fn a_view_of_another_plugin_has_its_own_keys_first() {
    let mut window = Window::new();
    window.enter_room();
    window.press("C-c");
    let next = window.sequence().next;
    let names = |start: &str| -> Vec<_> {
        let own = next.iter().filter(|next| next.keys.starts_with(start));
        own.map(|next| (next.keys.as_str(), next.command.as_str(), next.help.as_str())).collect()
    };
    assert_eq!(names("C-c"), [("C-c", "chat-send", "Helps with chat-send.")]);
    // `C-c a` cannot reach the usual command here.
    assert_eq!(names("a"), [("a C-l", "chat-list", "Helps with chat-list.")]);
    assert_eq!(names("r"), [("r", Command::Rename.name(), Command::Rename.help())]);
}

/// A plugin with commands for a file.
fn notes() -> Code {
    let own = |name, key| CodeCommand { files: true, ..command(name, &[], &[key]) };
    let commands = vec![own("notes-run", "C-c C-r"), own("notes-save", "C-x C-s")];
    Code { files: vec!["rs".into()], ..code("notes", commands) }
}

#[test]
fn a_file_has_the_keys_of_the_plugins_that_follow_it() {
    let mut window = Window::with([plugins(), vec![notes()]].concat());
    window.press("C-c");
    window.start(Ok(Answer::Done));
    let mut expected = usual("C-c");
    expected.push(("C-r".into(), "notes-run".into()));
    expected.sort();
    window.press("C-g");
    assert_eq!(window.next("C-c"), expected);
    window.press("C-g");
    // The commands of the editor keep their keys.
    assert_eq!(window.next("C-x"), usual("C-x"));
    window.press("C-g");
    let effects = window.session.editor.open("/");
    window.session.take(effects);
    window.session.answer(Ok(listed("/", items())));
    window.press("C-c");
    assert_eq!(window.sequence().next.iter().filter(|next| next.keys == "C-r").count(), 0);
}

#[test]
fn the_same_keys_of_two_plugins_run_the_first_command() {
    let other = CodeCommand { files: true, ..command("other-run", &[], &["C-c C-r"]) };
    let other = Code { files: vec!["rs".into()], ..code("other", vec![other]) };
    let mut window = Window::with([plugins(), vec![notes(), other]].concat());
    window.press("C-c");
    window.start(Ok(Answer::Done));
    window.press("C-g");
    let next = window.next("C-c");
    let own: Vec<_> = next.iter().filter(|(keys, _)| keys == "C-r").collect();
    assert_eq!(own, [&("C-r".to_owned(), "notes-run".to_owned())]);
    window.session.press("C-r");
    let last = window.session.calls.last().map(|request| request.call.clone());
    assert!(matches!(last, Some(Call::StartPlugin { plugin, .. }) if plugin == "notes"));
}

#[test]
fn a_list_covers_the_rows_of_a_block() {
    let mut window = Window::with([plugins(), vec![notes()]].concat());
    window.press("C-c C-r");
    let line = |row: u8| {
        let piece = Piece { cell: 0, text: format!("row {row}"), tone: Tone::Plain };
        Line { pieces: vec![piece], ..Line::default() }
    };
    let lines = Some((0..40).map(line).collect());
    let block = Block { id: BlockId(1), position: 0, lines, is_old: false, is_folded: false };
    let blocks = FromPlugin::Blocks { document: DocumentId(0), changes: 0, blocks: vec![block] };
    window.tell("notes", &blocks);
    window.session.editor.scroll(10);
    let first = |window: &mut Window| text(&window.draw().rows[0]);
    assert_eq!(first(&mut window), "row 9");
    window.press("C-x");
    window.start(Ok(Answer::Done));
    window.press("C-g");
    let whole = window.draw().rows;
    window.open("C-x", &["a", "b", "c"]);
    let rows = window.draw().rows;
    assert_eq!((rows.len(), &rows[..]), (whole.len() - 3, &whole[..whole.len() - 3]));
    window.press("C-g");
    assert_eq!(window.draw().rows, whole);
}

#[test]
fn a_listing_has_its_own_keys_first() {
    let mut window = Window::new();
    let effects = window.session.editor.open("/");
    window.session.take(effects);
    window.session.answer(Ok(listed("/", items())));
    window.draw();
    window.told();
    let next = window.next("*");
    assert!(next.contains(&("m".into(), Command::DiredMark.name().into())), "{next:?}");
    window.press("C-g");
    let next = window.next("C-x");
    for (keys, command) in [("C-q", Command::DiredEditNames), ("C-f", Command::OpenFile)] {
        assert!(next.contains(&(keys.into(), command.name().into())), "{next:?}");
    }
}

/// A window whose keys have modes.
fn with_modes() -> Window {
    let mut window = Window::new();
    window.session.editor.set_key_table(Some(read(TABLE).unwrap()));
    window.draw();
    window.told();
    window
}

#[test]
fn a_mode_has_its_own_keys_first() {
    let mut window = with_modes();
    let own = |keys: &str, words: &str| (keys.to_owned(), words.to_owned());
    let ends = [own("e", "go text-end"), own("g", "go text-start")];
    assert_eq!(window.next("g"), ends);
    window.press("C-g");
    assert_eq!(window.next("2 f"), [own("CHAR", "go find")]);
    window.press("C-g");
    assert_eq!(window.next("C-x"), usual("C-x"));
    window.press("C-g");
    // A mode that types has no list for a letter.
    window.press("i g");
    assert_eq!(window.told(), [ToPlugin::Pending(None)]);
}

/// An operator waits for its target like a key for the next one.
#[test]
fn the_targets_of_an_operator_follow_it() {
    let mut window = with_modes();
    window.press("d");
    let pending = window.sequence();
    assert_eq!(pending.keys, "d");
    let next: Vec<_> =
        pending.next.iter().map(|next| (next.keys.as_str(), next.command.as_str())).collect();
    for own in [("w", "go word"), ("g g", "go text-start"), ("i w", "select inside-word")] {
        assert!(next.contains(&own), "{next:?}");
    }
    // The key of the operator stands for lines, and no other command can follow.
    assert!(next.contains(&("d", "select lines")), "{next:?}");
    assert!(!next.iter().any(|(keys, _)| keys.starts_with("C-")), "{next:?}");
    window.press("i");
    let pending = window.sequence();
    assert_eq!((pending.keys.as_str(), pending.next.len()), ("d i", 1));
    window.press("w");
    assert_eq!(window.told(), [ToPlugin::Pending(None)]);
}

#[test]
fn the_keys_of_the_list_keep_the_operator() {
    let mut window = with_modes();
    let before = window.session.text();
    window.open("d", &["one", "two"]);
    window.press("C-h n");
    assert_eq!(window.session.editor.pending(), "d");
    window.press("d");
    assert_eq!(window.session.text(), before.split_once('\n').unwrap().1);
    assert_eq!(window.list(), Vec::<String>::new());
}

#[test]
fn text_and_the_keys_of_a_prompt_stay_in_the_window() {
    let mut window = Window::new();
    window.press("a C-a é RET M-x C-x C-c g C-g C-s a C-g");
    assert_eq!(window.told(), []);
    window.press("C-x C-f C-x d C-g");
    let sequence = |message| match message {
        ToPlugin::Pending(pending) => pending.map(|pending| pending.keys),
        other => panic!("{other:?}"),
    };
    let told: Vec<_> = window.told().into_iter().map(sequence).collect();
    assert_eq!(told, [Some("C-x".to_owned()), None]);
}

#[test]
fn the_keys_of_the_terminal_stay_in_the_window() {
    let mut window = Window::new();
    window.press("C-x t");
    window.session.answer(Ok(Answer::Terminal { terminal: TerminalId(1) }));
    window.draw();
    window.told();
    window.press("a C-c C-c C-h M-g RET");
    assert_eq!(window.told(), []);
    // The editor keeps C-x for itself.
    let next = window.next("C-x");
    assert!(next.contains(&("o".into(), "other-pane".into())));
    assert!(next.contains(&("C-j".into(), Command::ReadTerminal.name().into())));
}

#[test]
fn the_first_key_sequence_starts_the_plugin() {
    let mut window = Window::with(plugins());
    window.press("a C-a");
    assert_eq!(window.starts(), 0);
    window.press("C-x");
    assert_eq!(window.starts(), 1);
    window.press("C-g C-c");
    assert_eq!(window.starts(), 1);
    let messages = window.count(|call| matches!(call, Call::ToPlugin { .. }));
    assert_eq!(messages, 0, "they wait for the start");
    window.start(Ok(Answer::Done));
    let told = window.told();
    let is_known = |message: &ToPlugin| matches!(message, ToPlugin::Pending(Some(_)));
    assert_eq!(told.iter().map(is_known).collect::<Vec<_>>(), [true, false, true]);
    assert_eq!(window.session.editor.message(), "");
}

#[test]
fn a_window_without_such_a_plugin_starts_nothing() {
    let mut window = Window::with(vec![code(CHAT, vec![command(CHAT, &[], &[])])]);
    window.press("C-x C-g C-c C-g");
    assert_eq!(window.session.calls, []);
}

#[test]
fn a_plugin_that_has_stopped_does_not_start_again() {
    let mut window = Window::new();
    window.open("C-x", &["one"]);
    let reason = "KEYS cannot run".to_owned();
    window.hear(Event::PluginEnded { plugin: KEYS.into(), reason: reason.clone() });
    assert_eq!(window.list(), Vec::<String>::new());
    window.press("C-g");
    window.press("C-x C-g C-x C-g");
    assert_eq!(window.starts(), 0);

    // Another window has taken the plugin, so this one takes it back.
    let mut window = Window::new();
    window.session.editor.set_focus(false);
    window.hear(Event::PluginEnded { plugin: KEYS.into(), reason });
    assert_eq!(window.session.editor.message(), "");
    window.session.editor.set_focus(true);
    window.press("C-x");
    assert_eq!(window.starts(), 1);
}

#[test]
fn a_key_never_waits_for_the_plugin() {
    // The first plugin never starts, and the second one never sends a list.
    let starts: [fn() -> Window; 2] = [|| Window::with(plugins()), Window::new];
    for start in starts {
        let mut window = start();
        window.press("a C-x");
        assert!(matches!(window.told()[..], [] | [ToPlugin::Pending(Some(_))]));
        window.session.press("C-s");
        // A save starts with the format of the file.
        let calls: Vec<_> = window.session.calls.iter().map(|request| &request.call).collect();
        assert!(matches!(calls[..], [Call::Format { .. }]), "{calls:?}");
    }
}

#[test]
fn a_new_package_starts_with_the_next_key_sequence() {
    let mut window = Window::new();
    window.open("C-x", &["one"]);
    let effects = window.session.editor.hear_plugins(active(plugins(), 1));
    window.session.take(effects);
    assert_eq!(window.list(), Vec::<String>::new());
    assert_eq!(window.count(|call| matches!(call, Call::StopPlugin { .. })), 1);
    window.press("C-g C-x");
    assert_eq!(window.starts(), 1);
}

#[test]
fn a_plugin_whose_package_is_on_its_way_starts_later() {
    let mut window = Window::with(plugins());
    window.press("C-x");
    window.start(Err(Problem::UnknownPlugin));
    assert_eq!(window.session.editor.message(), "");
    window.press("C-g C-x");
    assert_eq!(window.starts(), 2);
    let (plugin, name) = (KEYS.to_owned(), "KEYS".to_owned());
    window.start(Err(Problem::RightsMissing { plugin, name, rights: vec!["sound".into()] }));
    assert_eq!(window.session.editor.message(), "KEYS does not have all of its rights");
    window.press("C-g C-x");
    assert_eq!(window.starts(), 2);
}

#[test]
fn the_list_closes_with_the_key_sequence() {
    for end in ["C-g", "C-s", "z", "ESC", "b"] {
        let mut window = Window::new();
        let number = window.open("C-x", &["one", "two"]);
        window.session.press(end);
        assert_eq!(window.session.editor.screen(24, 60).guide, [], "{end}");
        window.guide(number, &["late"]);
        assert_eq!(window.list(), Vec::<String>::new(), "{end}");
        assert_eq!(window.told().last(), Some(&ToPlugin::Pending(None)));
    }
}

#[test]
fn the_list_closes_without_the_keyboard_focus() {
    let mut window = Window::new();
    let number = window.open("C-x", &["one"]);
    window.session.editor.set_focus(false);
    assert_eq!(window.list(), Vec::<String>::new());
    assert_eq!(window.told(), [ToPlugin::Pending(None)]);
    window.guide(number, &["late"]);
    assert_eq!(window.list(), Vec::<String>::new());
    // The sequence is still pending when the focus returns.
    window.session.editor.set_focus(true);
    window.draw();
    assert_eq!(window.sequence().keys, "C-x");
}

#[test]
fn a_late_list_is_for_no_other_key_sequence() {
    let mut window = Window::new();
    window.press("C-x");
    let old = window.sequence().number;
    window.press("C-g C-x");
    window.guide(old, &["late"]);
    assert_eq!(window.list(), Vec::<String>::new());
    let new = window.sequence().number;
    window.guide(new, &["one"]);
    assert_eq!(window.list(), ["one"]);
    assert_eq!(window.draw().note, "1 of 2");
}

#[test]
fn a_longer_sequence_replaces_the_list() {
    let mut window = Window::new();
    let old = window.open("C-x", &["one", "two"]);
    window.press("v");
    assert_eq!(window.list(), ["one", "two"], "it stays until the next one arrives");
    let pending = window.sequence();
    assert_eq!(pending.keys, "C-x v");
    window.guide(old, &["old"]);
    assert_eq!(window.list(), ["one", "two"]);
    window.guide(pending.number, &["three"]);
    assert_eq!(window.list(), ["three"]);
    window.guide(pending.number, &[]);
    assert_eq!(window.list(), Vec::<String>::new());
}

#[test]
fn the_list_has_its_own_keys() {
    let mut window = Window::new();
    let number = window.open("C-x", &["one"]);
    window.press("C-h");
    assert_eq!(window.session.editor.pending(), "C-x C-h");
    assert_eq!(window.told(), [], "the sequence is the same");
    assert_eq!(window.list(), ["one"]);
    window.press("n");
    let run = ToPlugin::Run { command: "keys-more".into(), place: None };
    assert_eq!(window.told(), [run]);
    assert_eq!(window.session.editor.pending(), "C-x");
    window.guide(number, &["two"]);
    assert_eq!(window.list(), ["two"]);
    window.press("C-h z");
    assert_eq!(window.session.editor.message(), "C-x C-h z is undefined");
    assert_eq!(window.list(), Vec::<String>::new());

    // Without the list, the keys mean nothing.
    window.press("C-x C-h");
    assert_eq!(window.session.editor.message(), "C-x C-h is undefined");
    // A command of the list works only there.
    window.session.press("M-x");
    window.session.write("keys-more");
    window.press("RET");
    let message = "This command does not work here, only in KEYS";
    assert_eq!(window.session.editor.message(), message);
}

#[test]
fn the_text_moves_only_for_the_cursor() {
    let list = ["1", "2", "3", "4", "5"];
    let mut window = Window::new();
    assert_eq!(lines(&window.draw()), (1, 24));
    window.open("C-x", &list);
    assert_eq!(lines(&window.draw()), (1, 19));
    window.press("C-g");
    assert_eq!(lines(&window.draw()), (1, 24));

    window.press(&["C-n"; 21].join(" "));
    window.open("C-x", &list);
    assert_eq!(lines(&window.draw()), (4, 22), "line 22 has the cursor");
    assert_eq!(lines(&window.draw()), (4, 22));
    window.press("C-g");
    assert_eq!(lines(&window.draw()), (1, 24), "the text returns to its place");

    // A click is at a line that is visible, and the text does not move below the mouse.
    window.open("C-x", &list);
    let effects = window.session.editor.click(0, 0, false);
    window.session.take(effects);
    let screen = window.draw();
    assert_eq!(lines(&screen), (4, 22));
    assert!(screen.rows[0].is_current);
    // The user can scroll the text.
    window.session.editor.scroll(10);
    assert_eq!(lines(&window.draw()), (14, 32));
    window.press("C-x C-g");
    window.session.editor.scroll(0);
    let (top, bottom) = lines(&window.draw());
    assert_eq!(bottom - top, 23);
}

#[test]
fn a_pane_below_the_file_makes_room_for_the_list() {
    let mut window = Window::new();
    window.press("C-x t");
    window.session.answer(Ok(Answer::Terminal { terminal: TerminalId(1) }));
    let grid = |cursor| {
        let run = |row: u16| Run {
            cell: 0,
            text: format!("row {row}"),
            width: 5,
            fore: Hue::Text,
            back: Hue::Page,
            is_bold: false,
        };
        let rows = (0..9).map(|row| vec![run(row)]).collect();
        Event::Terminal {
            terminal: TerminalId(1),
            grid: Grid { rows, cursor: Some((cursor, 2)), ..Grid::default() },
        }
    };
    window.hear(grid(1));
    let before = window.draw();
    window.told();
    window.open("C-x", &["1", "2", "3"]);
    let screen = window.draw();
    assert_eq!(screen.rows, before.rows, "the file does not change");
    let pane = screen.terminal.unwrap();
    assert_eq!((pane.height, pane.grid.cursor), (6, Some((1, 2))));
    assert_eq!(pane.grid.rows[0][0].text, "row 0");
    // The rows move only for the cursor in the last ones.
    window.hear(grid(8));
    let pane = window.draw().terminal.unwrap();
    assert_eq!((pane.height, pane.grid.cursor), (6, Some((5, 2))));
    assert_eq!(pane.grid.rows[0][0].text, "row 3");
    window.press("C-g");
    let pane = window.draw().terminal.unwrap();
    assert_eq!((pane.height, pane.grid.cursor), (9, Some((8, 2))));
}

#[test]
fn a_low_pane_keeps_a_row_above_the_list() {
    let mut window = Window::new();
    window.press("C-h .");
    let describe = |asked: &&Request| matches!(asked.call, Call::Describe { .. });
    let id = window.session.calls.iter().find(describe).unwrap().id;
    window.session.reply(id, Ok(Answer::Description { title: "a".into(), text: Vec::new() }));
    let height = |window: &mut Window| {
        let screen = window.draw();
        (screen.rows.len() + screen.guide.len(), screen.documentation.unwrap().height)
    };
    let (rows, pane) = height(&mut window);
    assert_eq!(pane, 1);
    window.told();
    window.open("C-x", &["1", "2", "3"]);
    assert_eq!(height(&mut window), (rows, 1), "the file makes room for the list");
    window.press("C-g");
    assert_eq!(height(&mut window), (rows, 1));
}

#[test]
fn a_list_never_takes_more_than_a_quarter_of_the_window() {
    let mut window = Window::new();
    let list: Vec<_> = (0..40).map(|line| line.to_string()).collect();
    let list: Vec<_> = list.iter().map(String::as_str).collect();
    window.press("C-x");
    let number = window.sequence().number;
    window.guide(number, &list);
    assert_eq!(window.list().len(), 6);
    // Another height is another room for the list.
    window.size = (8, 60);
    let effects = window.session.editor.set_size(8, 60);
    window.session.take(effects);
    assert_eq!(window.list().len(), 2);
    assert_eq!(window.sequence().lines, 2);
    // A small window has no room.
    window.size = (3, 60);
    let effects = window.session.editor.set_size(3, 60);
    window.session.take(effects);
    window.draw();
    assert_eq!(window.told(), [ToPlugin::Pending(None)]);
    assert_eq!(window.list(), Vec::<String>::new());
}

#[test]
fn a_command_belongs_to_the_plugin_with_the_longer_id() {
    let plugins = ["chat", "chat-room"].map(|id| code(id, vec![command("chat-room", &[], &[])]));
    for plugins in [plugins.to_vec(), plugins.into_iter().rev().collect()] {
        let mut window = Window::with(plugins);
        window.session.press("M-x");
        window.session.write("chat-room");
        window.press("RET");
        let started = window.session.calls.iter().find_map(|request| match &request.call {
            Call::StartPlugin { plugin, .. } => Some(plugin.as_str()),
            _ => None,
        });
        assert_eq!(started, Some("chat-room"));
    }
}

proptest! {
    /// Each key that the plugin learns runs its command or continues the sequence, and no other key
    /// does.
    #[test]
    fn the_keys_that_can_follow_are_those_of_the_window(
        start in prop::sample::select(vec!["C-x", "C-c", "C-h", "M-g", "C-x p", "C-x v"]),
        key in prop::sample::select(
            DEFAULT_KEYS.iter().flat_map(|(keys, _)| keys.split(' ')).collect::<Vec<_>>()
        ),
    ) {
        let mut window = Window::new();
        let next = window.next(start);
        let is_known = next.iter().any(|(keys, _)| keys.split(' ').next() == Some(key));
        prop_assume!(key != "C-g");
        window.session.press(key);
        let undefined = format!("{start} {key} is undefined");
        prop_assert_eq!(!is_known, window.session.editor.message() == undefined);
    }
}
