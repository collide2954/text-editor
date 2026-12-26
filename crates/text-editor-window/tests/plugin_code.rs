//! Tests of the views, the commands and the questions of a plugin with a list of messages instead of
//! its code.
#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod session;

use proptest::prelude::*;
use text_editor_interface::{
    Answer, Form, FromPlugin, Input, Line, PictureId, Piece, Place, QuestionId, Strip, ToPlugin,
    Tone, View, ViewId, decode, encode,
};
use text_editor_plugin::{CodeCommand, Right};
use text_editor_protocol::{Answer as HostAnswer, Call, Event, PluginVersion, Problem};
use text_editor_window::{Code, Contents, Effect, PluginNews, Row};

use session::Session;

const LIST: ViewId = ViewId(1);
const ROOM: ViewId = ViewId(2);

fn command(name: &str, views: &[&str], keys: &[&str]) -> CodeCommand {
    let own = |list: &[&str]| list.iter().map(|text| (*text).to_owned()).collect();
    CodeCommand { name: name.into(), help: "Helps.".into(), views: own(views), keys: own(keys) }
}

fn code() -> Code {
    Code {
        id: "chat".into(),
        name: "Chat".into(),
        rights: vec![Right::Network, Right::Sound],
        commands: vec![
            command("chat-open", &["list", "room"], &["RET"]),
            command("chat-reply", &["room"], &["C-c C-r", "C-x C-r"]),
            command("chat", &[], &[]),
        ],
    }
}

fn version(id: &str) -> PluginVersion {
    PluginVersion { id: id.into(), version: "1.0.0".into(), sha256: [0; 32], file: None }
}

fn line(item: Option<u64>, text: &str) -> Line {
    let piece = Piece { cell: 0, text: text.into(), tone: Tone::Plain };
    Line { pieces: vec![piece], item, strip: None }
}

fn lines(items: std::ops::Range<u64>) -> Vec<Line> {
    items.map(|item| line(Some(item), &format!("line {item}"))).collect()
}

fn list(items: std::ops::Range<u64>) -> View {
    View {
        id: LIST,
        name: "*list*".into(),
        kind: "list".into(),
        status: String::new(),
        is_unfinished: false,
        lines: lines(items),
        input: None,
    }
}

fn room(items: std::ops::Range<u64>) -> View {
    View {
        id: ROOM,
        name: "Anna".into(),
        kind: "room".into(),
        status: "online".into(),
        input: Some(Input { prompt: "> ".into(), text: String::new() }),
        ..list(items)
    }
}

fn change(view: ViewId, first: u32, end: u32, lines: Vec<Line>) -> FromPlugin {
    FromPlugin::Change { view, first, end, lines }
}

struct Plugin {
    session: Session,
}

impl Plugin {
    /// An editor with the plugin, which has not started yet.
    fn installed() -> Self {
        let mut session = Session::with("text of a file");
        let contents = Contents { code: vec![code()], ..Contents::default() };
        let news =
            PluginNews::Active { plugins: vec![version("chat")], contents, message: String::new() };
        let effects = session.editor.hear_plugins(news);
        session.take(effects);
        session.take(Vec::new());
        let effects = session.editor.set_size(12, 40);
        session.take(effects);
        let mut plugin = Self { session };
        plugin.draw();
        plugin.session.calls.clear();
        plugin
    }

    fn started() -> Self {
        let mut plugin = Self::installed();
        plugin.command("chat");
        plugin.session.answer(Ok(HostAnswer::Done));
        plugin.told();
        plugin
    }

    /// The plugin with one visible view.
    fn with(view: View) -> Self {
        let mut plugin = Self::started();
        let id = view.id;
        plugin.tell(&FromPlugin::Open(view));
        plugin.tell(&FromPlugin::Show { view: id });
        plugin.draw();
        plugin.told();
        plugin
    }

    fn command(&mut self, name: &str) {
        self.session.press("M-x");
        self.session.write(name);
        self.session.press("RET");
    }

    fn hear(&mut self, event: Event) {
        let effects = self.session.editor.hear(event);
        self.session.take(effects);
    }

    fn tell(&mut self, message: &FromPlugin) {
        let message = encode(message).unwrap();
        self.hear(Event::FromPlugin { plugin: "chat".into(), message });
    }

    fn draw(&mut self) -> Vec<Row> {
        let screen = self.session.editor.screen(12, 40);
        let effects = self.session.editor.after_screen();
        self.session.take(effects);
        screen.rows
    }

    /// The messages to the plugin since the last call.
    fn told(&mut self) -> Vec<ToPlugin> {
        let calls = std::mem::take(&mut self.session.calls);
        let told = calls.into_iter().filter_map(|request| match request.call {
            Call::ToPlugin { plugin, message } => {
                assert_eq!(plugin, "chat");
                Some(decode(&message).unwrap())
            }
            _ => None,
        });
        told.collect()
    }

    fn runs(&mut self) -> Vec<(String, Option<Place>)> {
        let told = self.told().into_iter();
        let runs = told.filter_map(|message| match message {
            ToPlugin::Run { command, place } => Some((command, place)),
            _ => None,
        });
        runs.collect()
    }

    /// The last part of the view that the plugin knows to be visible.
    fn shown(&mut self) -> Option<(ViewId, std::ops::Range<u32>, bool, u32)> {
        self.draw();
        let told = self.told().into_iter().rev();
        let mut shown = told.filter_map(|message| match message {
            ToPlugin::Shown { view, first, end, is_read, changes } => {
                Some((view, first..end, is_read, changes))
            }
            _ => None,
        });
        shown.next()
    }

    fn rows(&mut self) -> Vec<String> {
        self.draw().iter().map(text).collect()
    }

    fn mode(&mut self) -> String {
        self.session.editor.screen(12, 40).mode.to_string()
    }

    fn bottom(&mut self) -> String {
        self.session.editor.screen(12, 40).bottom
    }

    fn name(&self) -> &str {
        self.session.editor.name()
    }

    fn message(&self) -> &str {
        self.session.editor.message()
    }

    fn input(&self) -> String {
        let text = self.session.text();
        text.rsplit_once('\n').map_or(text.clone(), |(_, input)| input.to_owned())
    }

    fn cursor(&self) -> usize {
        let document = self.session.editor.document();
        document.text().place(document.selections().primary().head).line
    }
}

/// The text of a row as the user sees it.
fn text(row: &Row) -> String {
    let mut cells = vec![' '; 80];
    let parts = row.parts.iter().map(|part| (part.cell, &part.text));
    for (cell, text) in row.pieces.iter().map(|piece| (piece.cell, &piece.text)).chain(parts) {
        for (place, character) in text.chars().enumerate() {
            cells[cell + place] = character;
        }
    }
    cells.iter().collect::<String>().trim_end().to_owned()
}

#[test]
fn the_first_command_asks_for_the_rights_and_then_starts_the_plugin() {
    let mut plugin = Plugin::installed();
    plugin.command("chat");
    let start = plugin.session.calls.last().unwrap();
    assert!(matches!(&start.call, Call::StartPlugin { plugin, width: 40, .. } if plugin == "chat"));
    let rights = vec!["network".to_owned(), "sound".to_owned()];
    let missing = Problem::RightsMissing {
        plugin: "chat".into(),
        name: "Chat".into(),
        rights: rights.clone(),
    };
    plugin.session.answer(Err(missing));
    let question = "Allow the Chat plugin to use network and sound? C-c y for yes, C-c n for no";
    plugin.session.editor.set_size(40, 80);
    let screen = plugin.session.editor.screen(40, 80);
    assert_eq!(screen.bottom, question);
    let help = screen.documentation.unwrap();
    assert_eq!(help.mode.name, "*trust*");
    let help: Vec<_> = help.rows.iter().map(text).collect();
    assert!(help.contains(&"sound       The speakers and the microphone".to_owned()), "{help:?}");

    plugin.session.calls.clear();
    plugin.session.press("C-c y");
    let allow = Call::AllowRights { plugin: "chat".into(), rights };
    assert_eq!(plugin.session.calls[0].call, allow);
    assert!(matches!(plugin.session.calls[1].call, Call::StartPlugin { .. }));
    assert_eq!(plugin.session.calls.len(), 2, "the command waits for the start");
    plugin.session.answer(Ok(HostAnswer::Done));
    assert_eq!(plugin.runs(), [("chat".to_owned(), None)]);
    assert!(plugin.session.editor.screen(12, 40).documentation.is_none());
    plugin.command("chat");
    assert_eq!(plugin.runs(), [("chat".to_owned(), None)], "it runs already");
    assert_eq!(plugin.session.remembered, ["chat", "chat"]);
}

#[test]
fn a_list_has_the_keys_of_its_plugin_and_of_the_editor() {
    let mut plugin = Plugin::with(list(0..3));
    assert_eq!(plugin.name(), "*list*");
    assert_eq!(plugin.rows(), ["line 0", "line 1", "line 2"]);
    assert_eq!(plugin.mode(), "U:%%-  *list*  All  (Chat)");
    plugin.session.press("n RET");
    let place = Place { view: LIST, line: 1, item: Some(1), input: None, cursor: None };
    assert_eq!(plugin.runs(), [("chat-open".to_owned(), Some(place))]);
    plugin.session.write("z");
    assert_eq!(plugin.message(), "z is undefined here");
    plugin.session.press("C-d");
    assert_eq!(plugin.session.text(), "line 0\nline 1\nline 2");
    plugin.session.press("p p SPC q");
    assert_eq!(plugin.name(), "a.rs");
    plugin.session.press("RET");
    assert_eq!(plugin.runs(), [], "the key belongs to the view");
    plugin.command("chat-open");
    assert_eq!(plugin.message(), "This command does not work here, only in Chat");
}

#[test]
fn the_window_keeps_its_own_keys() {
    let mut plugin = Plugin::with(room(0..2));
    plugin.session.press("C-x C-r");
    assert_eq!(plugin.runs(), []);
    assert_eq!(plugin.message(), "C-x C-r is undefined");
    plugin.session.press("C-c C-r");
    assert_eq!(plugin.runs()[0].0, "chat-reply");
}

#[test]
fn the_text_of_the_user_stays_when_the_lines_change() {
    let mut plugin = Plugin::with(room(0..2));
    assert_eq!(plugin.mode(), "U:---  Anna  All  (online)");
    plugin.session.write("Hello");
    assert_eq!(plugin.rows(), ["line 0", "line 1", "> Hello"]);
    plugin.session.press("left RET");
    let place =
        Place { view: ROOM, line: 2, item: None, input: Some("Hello".into()), cursor: Some(4) };
    assert_eq!(plugin.runs(), [("chat-open".to_owned(), Some(place))]);
    plugin.tell(&change(ROOM, 2, 2, lines(2..4)));
    plugin.tell(&change(ROOM, 0, 1, Vec::new()));
    assert_eq!(plugin.rows(), ["line 1", "line 2", "line 3", "> Hello"]);
    plugin.session.write("-");
    assert_eq!(plugin.input(), "Hell-o");
    plugin.session.press("C-/ C-/");
    assert_eq!(plugin.input(), "", "an undo covers only the input");
    assert_eq!(plugin.rows().len(), 4);
    plugin.tell(&FromPlugin::Status {
        view: ROOM,
        status: "types\nnow".into(),
        is_unfinished: false,
    });
    assert!(plugin.mode().ends_with("(types now)"), "{}", plugin.mode());
}

#[test]
fn no_key_changes_the_lines_of_the_plugin() {
    let mut plugin = Plugin::with(room(0..3));
    plugin.session.press("C-p C-k DEL C-w M-d C-y TAB M-;");
    assert_eq!(plugin.session.text(), "line 0\nline 1\nline 2\n");
    plugin.session.press("M-<");
    plugin.session.write("a");
    assert_eq!(plugin.session.text(), "line 0\nline 1\nline 2\na", "text goes to the input");
}

#[test]
fn the_plugin_replaces_only_the_text_that_it_knows() {
    let mut plugin = Plugin::with(room(0..1));
    plugin.session.write("sent more");
    let edit = |old: &str, new: &str, cursor| FromPlugin::Edit {
        view: ROOM,
        old: old.into(),
        new: new.into(),
        cursor,
    };
    plugin.tell(&edit("other", "", None));
    assert_eq!(plugin.input(), "sent more");
    plugin.tell(&edit("sent ", "", None));
    assert_eq!(plugin.input(), "more");
    plugin.session.write("!");
    assert_eq!(plugin.input(), "more!");
    plugin.tell(&edit("mo", "\u{e9}to", Some(3)));
    plugin.session.write("|");
    assert_eq!(plugin.input(), "\u{e9}t|ore!", "the cursor is a number of bytes");
    plugin.tell(&edit("\u{e9}t|ore!", "back\n", None));
    assert_eq!(plugin.session.text(), "line 0\nback");
}

#[test]
fn the_cursor_stays_at_its_item() {
    let mut plugin = Plugin::with(list(0..3));
    plugin.session.press("n n right");
    plugin.tell(&change(LIST, 0, 0, vec![line(Some(9), "new"), line(None, "")]));
    assert_eq!(plugin.cursor(), 4);
    plugin.tell(&change(LIST, 0, 5, vec![line(Some(2), "line 2"), line(Some(9), "new")]));
    assert_eq!(plugin.cursor(), 0);
    let document = plugin.session.editor.document();
    assert_eq!(document.selections().primary().head, 1);
}

#[test]
fn the_visible_lines_stay_when_others_come_before_them() {
    let mut plugin = Plugin::with(room(20..60));
    plugin.session.press("M-<");
    plugin.draw();
    plugin.session.press("C-n");
    let before = plugin.rows();
    assert_eq!((before[0].as_str(), before.len()), ("line 20", 12));
    plugin.tell(&change(ROOM, 0, 0, lines(0..20)));
    assert_eq!(plugin.rows(), before);
    assert_eq!(plugin.cursor(), 21);
    // At the end, new lines move the others up.
    plugin.session.press("M->");
    plugin.tell(&change(ROOM, 60, 60, lines(60..61)));
    let rows = plugin.rows();
    assert_eq!((rows[10].as_str(), rows[11].as_str()), ("line 60", ">"));
}

#[test]
fn the_plugin_knows_which_lines_are_visible() {
    let mut plugin = Plugin::started();
    plugin.tell(&FromPlugin::Open(room(0..40)));
    assert_eq!(plugin.shown(), None, "the view is not visible");
    plugin.tell(&FromPlugin::Show { view: ROOM });
    plugin.tell(&FromPlugin::Go { view: ROOM, line: 5, cell: 0 });
    assert_eq!(plugin.shown(), Some((ROOM, 5..17, true, 0)));
    assert_eq!(plugin.shown(), None, "nothing has changed");
    plugin.tell(&change(ROOM, 39, 40, Vec::new()));
    assert_eq!(plugin.shown(), Some((ROOM, 5..17, true, 1)));
    plugin.session.editor.set_focus(false);
    assert_eq!(plugin.shown(), Some((ROOM, 5..17, false, 1)));
    plugin.session.editor.set_focus(true);
    // The input is not one of the lines of the plugin.
    plugin.tell(&FromPlugin::Go { view: ROOM, line: 35, cell: 0 });
    assert_eq!(plugin.shown(), Some((ROOM, 28..39, true, 1)));
    assert_eq!(plugin.cursor(), 39, "the rest fits into the window");
    plugin.session.press("C-x b RET");
    assert_eq!(plugin.name(), "a.rs");
    assert_eq!(plugin.shown(), Some((ROOM, 0..0, false, 1)));
    plugin.tell(&FromPlugin::Open(room(0..3)));
    plugin.tell(&FromPlugin::Show { view: ROOM });
    assert_eq!(plugin.shown(), Some((ROOM, 0..3, true, 0)), "the changes count from the start");
}

#[test]
fn a_view_does_not_replace_what_the_user_types_into() {
    let mut plugin = Plugin::started();
    plugin.session.press("C-x C-f");
    plugin.tell(&FromPlugin::Open(list(0..3)));
    plugin.tell(&FromPlugin::Show { view: LIST });
    plugin.tell(&FromPlugin::Go { view: LIST, line: 1, cell: 2 });
    assert_eq!(plugin.name(), "a.rs");
    plugin.session.press("C-g");
    assert_eq!((plugin.name(), plugin.cursor()), ("*list*", 1));
    plugin.session.press("C-x");
    plugin.tell(&FromPlugin::Open(room(0..3)));
    plugin.tell(&FromPlugin::Show { view: ROOM });
    assert_eq!(plugin.name(), "*list*");
    plugin.session.press("h");
    assert_eq!(plugin.name(), "Anna");
}

#[test]
fn the_user_answers_the_questions_of_the_plugin() {
    let mut plugin = Plugin::started();
    let ask = |question, label: &str, form| FromPlugin::Ask {
        question: QuestionId(question),
        label: label.into(),
        form,
    };
    let answered = |question, answer| ToPlugin::Answered { question: QuestionId(question), answer };
    plugin.tell(&ask(1, "Name: ", Form::Text { initial: "Anna".into() }));
    plugin.tell(&ask(2, "Password: ", Form::Hidden));
    assert_eq!(plugin.bottom(), "Name: Anna");
    plugin.session.press("DEL e RET");
    assert_eq!(plugin.told(), [answered(1, Some(Answer::Text("Anne".into())))]);
    plugin.session.write("secret");
    plugin.session.press("left C-k");
    assert_eq!(plugin.bottom(), "Password: *****");
    assert!(!plugin.session.effects.iter().any(|effect| matches!(effect, Effect::Copy(_))));
    plugin.session.press("RET");
    assert_eq!(plugin.told(), [answered(2, Some(Answer::Hidden("secre".into())))]);
    for (key, answer) in
        [("y", Some(Answer::Confirmed(true))), ("n", Some(Answer::Confirmed(false))), ("C-g", None)]
    {
        plugin.tell(&ask(3, "Sign out?", Form::Confirmation));
        assert_eq!(plugin.bottom(), "Sign out? (y/n) ");
        plugin.session.press("x");
        plugin.session.press(key);
        assert_eq!(plugin.told(), [answered(3, answer)]);
    }
    plugin.tell(&ask(4, "File: ", Form::File));
    plugin.session.write("a.png");
    plugin.session.press("RET");
    let open = Call::OpenForPlugin { plugin: "chat".into(), question: 4, path: "~/a.png".into() };
    assert_eq!(plugin.session.calls.last().unwrap().call, open);
}

#[test]
fn a_question_does_not_take_the_keys_for_a_file() {
    let mut plugin = Plugin::started();
    let ask = |label: &str| FromPlugin::Ask {
        question: QuestionId(1),
        label: label.into(),
        form: Form::Hidden,
    };
    plugin.session.write("a");
    plugin.tell(&ask("Password: "));
    assert!(plugin.session.editor.prompt().is_none());
    assert_eq!(plugin.message(), "Chat has a question. M-x chat shows it");
    plugin.session.write("b");
    assert!(plugin.session.text().starts_with("ab"));
    // A new question with the same ID replaces the old one.
    plugin.tell(&ask("Wrong. Password: "));
    plugin.command("chat");
    assert_eq!(plugin.bottom(), "Wrong. Password: ");
    plugin.tell(&FromPlugin::Withdraw { question: QuestionId(2) });
    assert!(plugin.session.editor.prompt().is_some());
    plugin.tell(&FromPlugin::Withdraw { question: QuestionId(1) });
    assert!(plugin.session.editor.prompt().is_none());
    plugin.tell(&FromPlugin::Open(list(0..1)));
    plugin.session.press("C-x b");
    plugin.session.write("list");
    plugin.tell(&ask("Password: "));
    assert_eq!(plugin.bottom(), "Switch to: list");
    plugin.session.press("RET");
    assert_eq!(plugin.bottom(), "Password: ", "the view of the plugin is open");
}

#[test]
fn a_view_with_an_unsent_text_stays_after_the_end_of_the_plugin() {
    let mut plugin = Plugin::with(room(0..2));
    plugin.tell(&FromPlugin::Open(list(0..2)));
    plugin.tell(&FromPlugin::Count(3));
    assert!(plugin.mode().ends_with("(online)  Chat:3"), "{}", plugin.mode());
    plugin.session.write("not sent");
    plugin.hear(Event::PluginEnded { plugin: "chat".into(), reason: "Chat has crashed".into() });
    assert_eq!((plugin.message(), plugin.name()), ("Chat has crashed", "Anna"));
    assert_eq!(plugin.mode(), "U:---  Anna  All  (Chat, not running)");
    plugin.session.press("RET");
    assert_eq!(plugin.message(), "Chat is not running. M-x chat starts it");
    assert_eq!(plugin.runs(), []);

    plugin.command("chat");
    plugin.session.answer(Ok(HostAnswer::Done));
    plugin.tell(&FromPlugin::Open(View { id: ViewId(8), ..room(0..3) }));
    assert_eq!(plugin.rows(), ["line 0", "line 1", "line 2", "> not sent"]);
    plugin.told();
    plugin.session.press("RET");
    assert_eq!(plugin.runs()[0].1.as_ref().unwrap().view, ViewId(8));
}

#[test]
fn the_views_close_with_the_plugin() {
    let mut plugin = Plugin::with(room(0..2));
    plugin.tell(&FromPlugin::Open(list(0..2)));
    plugin.hear(Event::PluginEnded { plugin: "chat".into(), reason: "Signed out".into() });
    assert_eq!((plugin.name(), plugin.message()), ("a.rs", "Signed out"));
    plugin.session.press("C-x b");
    assert_eq!(plugin.message(), "No other file is open");

    let mut plugin = Plugin::with(room(0..2));
    plugin.session.editor.disconnect("The host has exited");
    assert_eq!((plugin.name(), plugin.message()), ("a.rs", "The host has exited"));
    plugin.command("chat");
    assert_eq!(plugin.message(), "The host has exited");
}

#[test]
fn a_plugin_that_has_gone_on_is_connected_without_a_command() {
    let mut plugin = Plugin::installed();
    plugin.hear(Event::PluginWaits { plugin: "chat".into() });
    assert!(matches!(plugin.session.calls.last().unwrap().call, Call::StartPlugin { .. }));
    plugin.session.answer(Ok(HostAnswer::Done));
    assert_eq!(plugin.told(), []);
    plugin.tell(&FromPlugin::Open(room(0..1)));
    assert_eq!(plugin.name(), "a.rs");
    plugin.tell(&FromPlugin::Count(2));
    assert!(plugin.mode().ends_with("  Chat:2"));
}

#[test]
fn a_wrong_message_stops_the_plugin() {
    let stop = Call::StopPlugin { plugin: "chat".into() };
    let wrong = [
        encode(&change(ROOM, 1, 9, Vec::new())).unwrap(),
        encode(&change(ROOM, 2, 1, Vec::new())).unwrap(),
        vec![0xff; 9],
        encode(&FromPlugin::Picture {
            picture: PictureId(1),
            width: 2,
            height: 2,
            pixels: vec![0; 3],
        })
        .unwrap(),
    ];
    for message in wrong {
        let mut plugin = Plugin::with(room(0..2));
        plugin.hear(Event::FromPlugin { plugin: "chat".into(), message });
        assert_eq!(plugin.session.calls.last().unwrap().call, stop);
        assert_eq!(plugin.message(), "Chat has stopped, because it sent a wrong message");
        assert_eq!(plugin.name(), "a.rs");
    }
    // A message about a view that the user has just closed is not wrong.
    let mut plugin = Plugin::with(room(0..2));
    plugin.session.press("C-x k");
    assert_eq!(plugin.told().last(), Some(&ToPlugin::Closed { view: ROOM }));
    plugin.tell(&change(ROOM, 1, 9, Vec::new()));
    assert_eq!(plugin.session.calls, []);
}

#[test]
fn a_view_with_something_unfinished_asks_before_it_closes() {
    let mut plugin = Plugin::with(room(0..2));
    plugin.session.write("Hi");
    plugin.tell(&FromPlugin::Close { view: ROOM });
    plugin.session.press("C-x k");
    let question = "The text in Anna is not sent. Discard it (d) or cancel (n)? ";
    assert_eq!(plugin.bottom(), question);
    plugin.session.press("n C-/");
    let status =
        |is_unfinished| FromPlugin::Status { view: ROOM, status: String::new(), is_unfinished };
    plugin.tell(&status(true));
    plugin.session.press("C-x C-c");
    assert_eq!(plugin.bottom(), "Anna has unfinished work. Quit anyway? (y/n) ");
    plugin.session.press("n");
    plugin.tell(&status(false));
    plugin.tell(&FromPlugin::Unfinished(Some("A file is not sent".into())));
    plugin.session.press("C-x C-c");
    assert_eq!(plugin.bottom(), "A file is not sent. Quit anyway? (y/n) ");
    plugin.session.press("n");
    plugin.told();
    plugin.tell(&FromPlugin::Close { view: ROOM });
    assert_eq!(plugin.name(), "a.rs");
    assert_eq!(plugin.told().last(), Some(&ToPlugin::Closed { view: ROOM }));
}

#[test]
fn a_picture_is_drawn_when_it_has_arrived() {
    let picture = PictureId(4);
    let strip = |row| Strip { picture, cell: 2, width: 6, height: 2, row };
    let mut view = room(0..0);
    view.lines = vec![
        Line { strip: Some(strip(0)), ..line(Some(1), "[Picture]") },
        Line { strip: Some(strip(1)), ..line(Some(1), "") },
    ];
    let mut plugin = Plugin::with(view);
    let rows = plugin.draw();
    assert!(rows.iter().all(|row| row.picture.is_none()));
    plugin.tell(&FromPlugin::Picture { picture, width: 1, height: 1, pixels: vec![9; 4] });
    let drawn: Vec<_> = plugin.draw().iter().filter_map(|row| row.picture.clone()).collect();
    assert_eq!(drawn.iter().map(|row| row.row).collect::<Vec<_>>(), [0, 1]);
    assert_eq!((drawn[0].cell, drawn[0].area), (2, [6, 2]));
    plugin.tell(&FromPlugin::Forget { picture });
    assert!(plugin.draw().iter().all(|row| row.picture.is_none()));
}

#[test]
fn a_page_opens_only_with_the_right_to_use_the_network() {
    let mut plugin = Plugin::started();
    let page = "https://example.org/a".to_owned();
    plugin.tell(&FromPlugin::Browse(page.clone()));
    assert_eq!(plugin.session.effects.pop(), Some(Effect::Browse(page.clone())));
    for other in ["file:///etc/passwd", "/bin/sh", "javascript:alert(1)", "https://a\n"] {
        plugin.tell(&FromPlugin::Browse(other.into()));
        assert_eq!(plugin.message(), "Chat is not allowed to open this page");
    }
    let code = Code { rights: vec![Right::Sound], ..code() };
    let contents = Contents { code: vec![code], ..Contents::default() };
    plugin.session.editor.hear_plugins(PluginNews::Contents(contents));
    plugin.tell(&FromPlugin::Browse(page));
    assert!(!plugin.session.effects.iter().any(|effect| matches!(effect, Effect::Browse(_))));
}

#[test]
fn a_plugin_that_is_no_longer_active_stops() {
    let mut plugin = Plugin::with(list(0..2));
    let effects = plugin.session.editor.set_plugins(vec![version("rust")]);
    plugin.session.take(effects);
    let stop = Call::StopPlugin { plugin: "chat".into() };
    assert_eq!(plugin.session.calls[0].call, stop);
    plugin.session.calls.clear();
    plugin.hear(Event::PluginWaits { plugin: "chat".into() });
    assert_eq!(plugin.session.calls[0].call, stop);
}

#[test]
fn the_next_command_starts_the_new_code() {
    let mut plugin = Plugin::with(list(0..2));
    let new = PluginVersion { sha256: [1; 32], file: Some("/a.wasm".into()), ..version("chat") };
    let contents = Contents { code: vec![code()], ..Contents::default() };
    let message = "The Chat plugin is loaded".into();
    let news = PluginNews::Active { plugins: vec![new], contents, message };
    let effects = plugin.session.editor.hear_plugins(news);
    plugin.session.take(effects);
    let calls = |plugin: &mut Plugin| {
        std::mem::take(&mut plugin.session.calls).into_iter().map(|request| request.call).collect()
    };
    let stop = Call::StopPlugin { plugin: "chat".into() };
    let made: Vec<_> = calls(&mut plugin);
    assert_eq!((&made[0], plugin.name()), (&stop, "a.rs"));
    plugin.hear(Event::PluginEnded { plugin: "chat".into(), reason: "Chat has stopped".into() });
    assert_eq!(plugin.message(), "The Chat plugin is loaded");
    plugin.command("chat");
    let made: Vec<_> = calls(&mut plugin);
    assert!(matches!(made.last(), Some(Call::StartPlugin { .. })), "{made:?}");
}

#[test]
fn a_plugin_gets_the_new_width() {
    let mut plugin = Plugin::with(list(0..2));
    let effects = plugin.session.editor.set_size(12, 60);
    plugin.session.take(effects);
    let effects = plugin.session.editor.set_size(20, 60);
    plugin.session.take(effects);
    assert_eq!(plugin.told(), [ToPlugin::Resized { width: 60 }]);
}

#[test]
fn a_long_input_is_wrapped_and_the_cursor_moves_by_rows() {
    let mut plugin = Plugin::with(room(0..2));
    for _ in 0..12 {
        plugin.session.write("words ");
    }
    let rows = plugin.rows();
    assert_eq!(rows.len(), 4);
    assert!(rows[2].starts_with("> words words") && rows[3].starts_with("  words"), "{rows:?}");
    plugin.session.press("C-a C-n");
    plugin.session.write("|");
    assert!(plugin.rows()[3].starts_with("  |words"), "{:?}", plugin.rows());
    plugin.session.press("C-p C-p");
    assert_eq!(plugin.cursor(), 1);
    plugin.session.press("S-RET");
    let other = Session::with("");
    assert_eq!(other.text(), "");
}

/// A key of the user or a message of the plugin.
#[derive(Clone, Debug)]
enum Step {
    Key(&'static str),
    Change(usize, usize, Vec<(Option<u64>, String)>),
    Go(u32),
    Open(bool),
    Edit(String),
    Show(bool),
}

fn step() -> impl Strategy<Value = Step> {
    let keys = prop::sample::select(vec![
        "a", "b", "RET", "S-RET", "DEL", "C-p", "C-n", "C-v", "M-v", "M-<", "M->", "C-SPC", "C-w",
        "C-y", "C-/", "C-S-z", "C-k", "left", "right", "C-S-up", "M-b", "C-g", "SPC", "M-w",
    ]);
    let line = (prop::option::of(0_u64..12), "[a-c\u{6f22} ]{0,50}");
    prop_oneof![
        6 => keys.prop_map(Step::Key),
        4 => (0_usize..20, 0_usize..20, prop::collection::vec(line, 0..6))
            .prop_map(|(first, count, lines)| Step::Change(first, count, lines)),
        1 => (0_u32..30).prop_map(Step::Go),
        1 => any::<bool>().prop_map(Step::Open),
        1 => "[a-c\n]{0,4}".prop_map(Step::Edit),
        1 => any::<bool>().prop_map(Step::Show),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(128))]

    #[test]
    fn a_view_stays_whole_whatever_happens(steps in prop::collection::vec(step(), 1..60)) {
        let mut plugin = Plugin::with(room(0..5));
        plugin.tell(&FromPlugin::Open(list(0..5)));
        let mut own = lines(0..5);
        let whole = |own: &[Line]| {
            let texts: Vec<_> = own.iter().map(|line| line.pieces[0].text.as_str()).collect();
            if texts.is_empty() { String::new() } else { texts.join("\n") + "\n" }
        };
        for step in steps {
            match step {
                Step::Key(key) => plugin.session.press(key),
                Step::Change(first, count, new) => {
                    let first = first.min(own.len());
                    let end = (first + count).min(own.len());
                    let new: Vec<_> = new.iter().map(|(item, text)| line(*item, text)).collect();
                    own.splice(first..end, new.iter().cloned());
                    let number = |line: usize| u32::try_from(line).unwrap();
                    plugin.tell(&change(ROOM, number(first), number(end), new));
                }
                Step::Go(line) => plugin.tell(&FromPlugin::Go { view: ROOM, line, cell: 3 }),
                Step::Open(is_long) => {
                    own = lines(0..if is_long { 30 } else { 2 });
                    plugin.tell(&FromPlugin::Open(View { lines: own.clone(), ..room(0..0) }));
                }
                Step::Edit(new) => {
                    let edit = FromPlugin::Edit { view: ROOM, old: String::new(), new, cursor: None };
                    plugin.tell(&edit);
                }
                Step::Show(is_room) => {
                    plugin.tell(&FromPlugin::Show { view: if is_room { ROOM } else { LIST } });
                }
            }
            plugin.draw();
            if plugin.name() == "Anna" {
                let text = plugin.session.text();
                prop_assert!(text.starts_with(&whole(&own)), "{text:?} without {own:?}");
            } else {
                prop_assert_eq!(plugin.name(), "*list*");
            }
        }
        prop_assert!(!plugin.message().contains("wrong message"));
    }
}
