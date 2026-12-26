//! The keys in the parts of the editor beside the files.
#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]
#![allow(dead_code, reason = "each test program uses a part of the session")]

mod session;

use session::{Session, table};
use text_editor_interface::{FromPlugin, Input, Line, Piece, Tone, View, ViewId, encode};
use text_editor_plugin::CodeCommand;
use text_editor_protocol::{Answer, Call, Event, Folder, Item, ItemKind, Passage, PluginVersion};
use text_editor_window::{Code, Contents, PluginNews};

const TEXT: &str = "one two\nthree four\n";

fn session() -> Session {
    Session::new(TEXT, &table())
}

/// Returns the line of the cursor, counted from 1.
fn line(session: &Session) -> usize {
    session.place().0
}

#[test]
fn the_mode_line_names_each_mode() {
    let mut session = session();
    for (keys, mode) in [
        ("i", "<I>"),
        ("<ESC>", "<N>"),
        ("R", "<R>"),
        ("<ESC>", "<N>"),
        ("v", "<V>"),
        ("V", "<Vl>"),
        ("<C-v>", "<Vb>"),
        ("<C-v>", "<N>"),
        ("c", "<O>"),
        ("<ESC>", "<N>"),
        ("3", "<N>"),
        ("i<C-o>", "<N>"),
        ("w", "<I>"),
    ] {
        session.press(keys);
        assert_eq!(session.mode(), mode, "{keys}");
    }
}

/// Emacs keys without another meaning in Vim still work in each mode.
#[test]
fn the_keys_of_the_editor_stay() {
    let mut session = session();
    session.press("<M-f><C-x>u");
    assert_eq!(session.place(), (1, 4));
    session.press("i<C-e>!<C-a>?<ESC>");
    assert_eq!(session.text(), "?one two!\nthree four\n");
    // A backslash hands the next keys to the editor in the other modes.
    session.press("\\<C-e>");
    assert_eq!(session.place(), (1, 9));
    session.press("<M-x>");
    assert_eq!((session.bottom().as_str(), session.mode().as_str()), ("M-x ", "<I>"));
}

#[test]
fn a_prompt_has_a_normal_mode_too() {
    let mut session = session();
    session.press("<M-x>save as<ESC>");
    assert_eq!((session.bottom().as_str(), session.mode().as_str()), ("M-x save as", "<N>"));
    session.press("bcwfile<ESC>");
    assert_eq!((session.bottom().as_str(), session.mode().as_str()), ("M-x save file", "<N>"));
    session.press("0xxiS<ESC>");
    assert_eq!((session.bottom().as_str(), session.mode().as_str()), ("M-x Sve file", "<N>"));
    // The keys for a new line have no meaning in one.
    session.press("oO");
    assert_eq!(session.bottom(), "M-x Sve file");
    session.press("yw<ESC>");
    assert_eq!((session.bottom().as_str(), session.mode().as_str()), ("", "<N>"));
    assert_eq!(session.clipboard, "Sve ");
    session.press("<M-x>a<C-g>");
    assert_eq!((session.bottom().as_str(), session.text().as_str()), ("", TEXT));
    // The keys of insert mode work in a prompt too.
    session.press("\"ayiw<M-x>save file<C-w><C-r>a");
    assert_eq!(session.bottom(), "M-x save one");
}

fn listing() -> Session {
    let mut session = session();
    let effects = session.editor.open("/work");
    session.take(effects);
    let item = |name: &&str| Item {
        name: (*name).into(),
        kind: ItemKind::File,
        mode: "-rw-r--r--".into(),
        links: 1,
        owner: "me".into(),
        group: "us".into(),
        size: 1,
        changed: None,
    };
    let items = ["a", "b", "c", "d", "e"].iter().map(item).collect();
    session.answer(Answer::Folder(Folder { path: "/work".into(), items }));
    session.calls.clear();
    session
}

#[test]
fn a_listing_has_the_movements_and_keeps_its_own_keys() {
    let mut session = listing();
    let first = line(&session);
    for (keys, expected) in
        [("j", first + 1), ("3j", first + 4), ("k", first + 3), ("gg", 1), ("G", first + 4)]
    {
        session.press(keys);
        assert_eq!((line(&session), session.mode().as_str()), (expected, "<N>"), "{keys}");
    }
    // The mark of the listing, and not an operator.
    let before = session.text();
    session.press("d");
    assert_eq!((session.mode().as_str(), session.editor.pending().as_str()), ("<N>", ""));
    assert_eq!(session.text(), before);
    session.press("gr");
    assert!(session.calls.iter().any(|request| matches!(request.call, Call::List { .. })));
    // A selection ends in the mode of the listing.
    session.press("kVy");
    assert_eq!(session.mode(), "<N>");
    assert_eq!(session.clipboard, "d\n");
    session.press("vjc");
    assert_eq!((session.mode().as_str(), session.text()), ("<N>", before));
}

#[test]
fn a_listing_has_the_search_and_the_scrolling() {
    let mut session = listing();
    let first = line(&session);
    for (keys, expected) in [
        ("/d<RET>", first + 3),
        ("gg/txt<RET>", 1),
        ("/[bd]<C-g>", 1),
        ("?e<RET>", first + 4),
        ("gg<C-d>", first + 4),
        ("<C-u>", 1),
    ] {
        session.press(keys);
        assert_eq!((line(&session), session.mode().as_str()), (expected, "<N>"), "{keys}");
    }
    session.press(":e b.txt<RET>");
    assert!(session.calls.iter().any(|request| matches!(request.call, Call::Open { .. })));
}

fn command(name: &str, views: &[&str], keys: &[&str]) -> CodeCommand {
    let own = |list: &[&str]| list.iter().map(|text| (*text).to_owned()).collect();
    CodeCommand {
        name: name.into(),
        help: "Helps.".into(),
        views: own(views),
        files: false,
        keys: own(keys),
        project: false,
    }
}

/// A chat with 9 messages, which has an input or not.
fn room(has_input: bool) -> Session {
    let mut session = session();
    let commands = vec![
        command("chat", &[], &[]),
        command("chat-send", &["room", "list"], &["RET"]),
        command("chat-join", &["list"], &["j"]),
        command("chat-top", &["list"], &["g"]),
    ];
    let code = Code {
        id: "chat".into(),
        name: "Chat".into(),
        rights: Vec::new(),
        files: Vec::new(),
        commands,
        buttons: Vec::new(),
    };
    let plugin =
        PluginVersion { id: "chat".into(), version: "1.0.0".into(), ..PluginVersion::default() };
    let contents = Contents { code: vec![code], keys: vec![table()], ..Contents::default() };
    let effects = session.editor.hear_plugins(PluginNews::Active {
        plugins: vec![plugin],
        contents,
        message: String::new(),
    });
    session.take(effects);
    session.press("<M-x>chat<RET>");
    session.answer(Answer::Done);
    let line = |number: u64| Line {
        pieces: vec![Piece::new(0, format!("message {number}"), Tone::Plain)],
        item: Some(number),
        strip: None,
    };
    let view = View {
        id: ViewId(1),
        name: "Anna".into(),
        kind: if has_input { "room" } else { "list" }.into(),
        status: String::new(),
        is_unfinished: false,
        lines: (1..10).map(line).collect(),
        input: has_input.then(|| Input { prompt: "> ".into(), text: String::new() }),
    };
    for message in [FromPlugin::Open(view), FromPlugin::Show { view: ViewId(1) }] {
        let message = encode(&message).unwrap();
        let effects = session.editor.hear(Event::FromPlugin { plugin: "chat".into(), message });
        session.take(effects);
    }
    session.calls.clear();
    session
}

/// Returns the names of the commands of the chat that the keys have run.
fn runs(session: &mut Session) -> Vec<String> {
    let calls = std::mem::take(&mut session.calls);
    calls.iter().map(|request| format!("{:?}", request.call)).collect()
}

#[test]
fn a_chat_starts_at_its_input() {
    let mut session = room(true);
    assert_eq!(session.mode(), "<I>");
    session.press("jog");
    assert_eq!(session.text().lines().last(), Some("jog"));
    session.press("<ESC>");
    assert_eq!(session.mode(), "<N>");
    session.press("bcwrun<ESC>");
    assert_eq!(session.text().lines().last(), Some("run"));
    session.press("3kyiw");
    assert_eq!((line(&session), session.clipboard.as_str()), (7, "message"));
    // RET belongs to the chat in both modes.
    session.press("<RET>");
    assert_eq!(runs(&mut session).len(), 1);
    // Text goes to the input from each line.
    session.press("i!");
    assert_eq!(session.text().lines().last(), Some("run!"));
}

#[test]
fn a_view_without_an_input_keeps_its_keys() {
    let mut session = room(false);
    assert_eq!(session.mode(), "<N>");
    session.press("jj");
    assert_eq!((line(&session), runs(&mut session).len()), (3, 0));
    session.press("gg");
    assert_eq!((line(&session), runs(&mut session).len()), (1, 0));
    for keys in ["<RET>", "gr", "\\j"] {
        session.press(keys);
        assert_eq!(runs(&mut session).len(), 1, "{keys}");
        assert_eq!(line(&session), 1);
    }
}

#[test]
fn a_view_has_the_search_and_the_scrolling() {
    for has_input in [false, true] {
        let mut session = room(has_input);
        session.press("<ESC>gg/message 5<RET>");
        assert_eq!((line(&session), session.mode().as_str()), (5, "<N>"));
        session.press("?mess<RET>");
        assert_eq!(line(&session), 4);
        session.press("nn");
        assert_eq!(line(&session), 2);
        session.press("NNN");
        assert_eq!(line(&session), 5);
        session.press("gg<C-d>");
        println!("{} {}", line(&session), session.text());
        session.press("<C-u>");
        assert_eq!(line(&session), 1);
        assert_eq!(runs(&mut session).len(), 0);
    }
}

#[test]
fn the_documentation_has_the_keys_for_reading() {
    let mut session = session();
    session.press("K");
    assert!(matches!(session.calls.last().unwrap().call, Call::Describe { .. }));
    let passage = |line: i32| {
        let text = if line % 2 == 0 { String::new() } else { format!("line {}", line / 2 + 1) };
        Passage { text, ..Passage::default() }
    };
    let text = (1..120).map(passage).collect();
    session.answer(Answer::Description { title: "one".into(), text });
    for (keys, line) in
        [("", 1), ("/line 7<RET>", 15), ("<C-d>", 19), ("<C-u>", 15), ("n", 15), ("G", 121)]
    {
        session.press(keys);
        let mode = session.editor.screen(24, 80).documentation.unwrap().mode;
        assert_eq!((mode.place.unwrap().0, mode.editing.as_deref()), (line, Some("<N>")), "{keys}");
    }
    // The keys return to the file, and the pane stays open.
    session.press("<C-w>wx");
    assert_eq!(session.text(), TEXT[1..]);
    session.press("<C-w>jx");
    assert_eq!(session.text(), TEXT[1..]);
    session.press("q");
    assert!(session.editor.screen(24, 80).documentation.is_none());
}

/// Short lines get spaces up to the column of a block, so a block can become much larger than its
/// text.
#[test]
fn a_block_does_not_make_a_text_that_is_too_large() {
    let text = format!("{}\n{}", "x".repeat(30_000), "y\n".repeat(10_000));
    let mut session = Session::new(&text, &table());
    for keys in ["$<C-v>GA", "<ESC><ESC>gg<C-v>G$y$99999p"] {
        session.press(keys);
        let told = session.editor.screen(20, 80).bottom;
        assert_eq!(told, "The text would be too large for a file", "{keys}");
        assert_eq!(session.text(), text);
    }
}
