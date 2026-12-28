//! Pictures of the views of a plugin, with fictional people, and of the list of plugins.

use std::fs;
use std::path::Path;

use text_editor_interface::chat::{Reaction, Talk, list_skeleton, talk_skeleton};
use text_editor_interface::{
    Block, BlockId, Choice, DocumentId, Form, FromPlugin, Input, Line, PictureId, Piece,
    QuestionId, Strip, Tone, View, ViewId, encode,
};
use text_editor_plugin::{Manifest, plugin_folder};
use text_editor_protocol::{Answer, Call, Difference, Event, Fault, FileId, PluginVersion, Reply};
use text_editor_window::{Code, CodeCommand, Contents, Editor, Effect, PluginNews};

use crate::page::tests::assert_picture;

const WIDTH: usize = 82;
const LIST: ViewId = ViewId(1);
const ROOM: ViewId = ViewId(2);
const PICTURE: PictureId = PictureId(1);

fn line(item: u64, pieces: &[(u16, Tone, &str)]) -> Line {
    let piece = |(cell, tone, text): &(u16, Tone, &str)| Piece {
        cell: *cell,
        text: (*text).into(),
        tone: *tone,
    };
    Line { pieces: pieces.iter().map(piece).collect(), item: Some(item), strip: None }
}

fn list() -> View {
    use Tone::{New, Plain, Quiet};
    let lines = vec![
        line(
            1,
            &[
                (4, New, "2"),
                (7, New, "Layout"),
                (30, Quiet, "Mira Holt: Me too, please."),
                (76, Quiet, "09:34"),
            ],
        ),
        line(
            2,
            &[
                (4, New, "1"),
                (7, New, "Jonas Weber"),
                (30, Quiet, "Voice message, 0:12"),
                (76, Quiet, "09:21"),
            ],
        ),
        line(
            3,
            &[(7, Plain, "Aunt Ruth"), (30, Quiet, "See you on Saturday!"), (76, Quiet, "24 Dec")],
        ),
        line(
            4,
            &[
                (7, Plain, "Tom\u{e1}s Rivera"),
                (30, Quiet, "The view from the office"),
                (77, Quiet, "3 Dec"),
            ],
        ),
    ];
    View {
        id: LIST,
        name: "*chats*".into(),
        kind: "list".into(),
        status: "online".into(),
        is_unfinished: false,
        lines,
        input: None,
    }
}

fn room() -> View {
    use Tone::{Plain, Quiet, Wrong};
    let strip = |row| Strip { picture: PICTURE, cell: 18, width: 40, height: 12, row };
    let mut lines = vec![line(0, &[(18, Quiet, "Friday, 25 December 2026")])];
    lines.extend((0..12).map(|row| {
        let sender: &[_] = if row == 0 {
            &[(0, Quiet, "09:12"), (7, Plain, "Mira Holt"), (18, Quiet, "[Picture]")]
        } else {
            &[]
        };
        Line { strip: Some(strip(row)), ..line(1, sender) }
    }));
    lines.extend([
        line(1, &[(18, Plain, "This is the listing on the small screen.")]),
        line(2, &[(0, Quiet, "09:20"), (7, Plain, "Jonas"), (18, Quiet, "[Voice message, 1:07]")]),
        line(3, &[(0, Quiet, "09:31"), (7, Quiet, "You"), (18, Plain, "I will change it today.")]),
        line(3, &[(18, Wrong, "Not sent: the connection is closed")]),
    ]);
    View {
        id: ROOM,
        name: "Layout".into(),
        kind: "room".into(),
        lines,
        input: Some(Input { prompt: "Message: ".into(), text: String::new() }),
        ..list()
    }
}

/// A chat with replies and reactions.
fn dinner() -> View {
    use Tone::{Plain, Quiet};
    const PLAN: &str = "Dinner on Sunday at 8? I can bring the salad and the bread.";
    const GUEST: &str = "Yes, and I will bring the dessert. Is there still space for my sister?";
    let reaction = |emoji: &str, count, is_own| Reaction { emoji: emoji.into(), count, is_own };
    let mut talk = Talk::new(["Mira Holt", "Jonas", "You"], WIDTH);
    talk.day("Saturday, 26 December 2026");

    let mut plan = talk.text(PLAN, Plain);
    plan.extend(talk.reactions(&[
        reaction("\u{1f44d}", 3, true),
        reaction("\u{2764}", 1, false),
        reaction("\u{1f389}", 2, false),
    ]));
    talk.add(1, "18:02", Some(("Mira Holt", Quiet)), plan);

    let mut guest = vec![talk.quote(Some(&format!("Mira Holt: {PLAN}")))];
    guest.extend(talk.text(GUEST, Plain));
    talk.note(&mut guest, "(edited)");
    talk.add(2, "18:04", Some(("Jonas", Quiet)), guest);

    let mut answer = vec![talk.quote(Some(&format!("Jonas: {GUEST}")))];
    answer.extend(talk.text("Of course \u{1f600}\u{1f468}\u{200d}\u{1f373} See you then.", Plain));
    answer.extend(talk.reactions(&[reaction("\u{1f525}", 12, false)]));
    talk.add(3, "18:05", Some(("You", Quiet)), answer);

    let mut lines = talk.into_lines();
    lines.push(line(9, &[(0, Plain, "Reply to Mira Holt: Dinner on Sunday at 8?")]));
    let input = Some(Input { prompt: "> ".into(), text: "I found a recipe".into() });
    View { id: ROOM, name: "Dinner".into(), kind: "room".into(), lines, input, ..list() }
}

/// An editor with a plugin in place of a host.
struct Session {
    editor: Editor,
    last: u64,
}

impl Session {
    fn new(rows: usize) -> Self {
        let mut session = Self { editor: Editor::default(), last: 0 };
        let command = CodeCommand {
            name: "chat".into(),
            help: "Lists the chats.".into(),
            views: Vec::new(),
            files: false,
            keys: Vec::new(),
            project: false,
        };
        let count = CodeCommand { name: "count".into(), files: true, ..command.clone() };
        let code = Code {
            id: "chat".into(),
            name: "Chat".into(),
            rights: Vec::new(),
            files: vec!["md".into()],
            edits: false,
            commands: vec![command, count],
            buttons: Vec::new(),
        };
        let plugin = PluginVersion {
            id: "chat".into(),
            version: "1.0.0".into(),
            sha256: [0; 32],
            file: None,
        };
        let news = PluginNews::Active {
            plugins: vec![plugin],
            contents: Contents { code: vec![code], ..Contents::default() },
            message: String::new(),
        };
        let effects = session.editor.hear_plugins(news);
        session.take(effects);
        let effects = session.editor.set_size(rows, WIDTH);
        session.take(effects);
        session
    }

    /// Starts the plugin with a command.
    fn start(&mut self, command: &str) {
        self.press("M-x");
        self.editor.paste(command);
        self.press("RET");
        self.answer(Answer::Done);
    }

    fn answer(&mut self, answer: Answer) {
        let effects = self.editor.receive(Reply { id: self.last, result: Ok(answer) });
        self.take(effects);
    }

    fn take(&mut self, effects: Vec<Effect>) {
        for effect in effects {
            if let Effect::Send(request) = effect
                && matches!(request.call, Call::Open { .. } | Call::StartPlugin { .. })
            {
                self.last = request.id;
            }
        }
    }

    fn press(&mut self, keys: &str) {
        for key in keys.split(' ') {
            let effects = self.editor.press(key.parse().unwrap());
            self.take(effects);
        }
    }

    fn tell(&mut self, message: &FromPlugin) {
        let message = encode(message).unwrap();
        self.editor.hear(Event::FromPlugin { plugin: "chat".into(), message });
    }
}

/// Returns the size and the pixels of a picture of the tests in this folder, with four bytes for
/// each pixel.
fn screenshot(name: &str) -> ([u32; 2], Vec<u8>) {
    let file = format!("{}/tests/{name}-tiny-skia.png", env!("CARGO_MANIFEST_DIR"));
    let file = std::io::BufReader::new(fs::File::open(file).unwrap());
    let mut reader = png::Decoder::new(file).read_info().unwrap();
    let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
    let frame = reader.next_frame(&mut pixels).unwrap();
    assert_eq!(frame.color_type, png::ColorType::Rgba);
    ([frame.width, frame.height], pixels)
}

#[test]
fn the_views_of_a_plugin_look_as_they_did() {
    let mut session = Session::new(22);
    session.start("chat");
    session.tell(&FromPlugin::Open(list()));
    session.tell(&FromPlugin::Show { view: LIST });
    session.tell(&FromPlugin::Go { view: LIST, line: 1, cell: 7 });
    session.tell(&FromPlugin::Count(2));
    let size = (720.0, 488.0);
    assert_picture("view-list", &session.editor.screen(22, WIDTH), size, None);

    session.tell(&FromPlugin::Open(room()));
    session.tell(&FromPlugin::Show { view: ROOM });
    let ([width, height], pixels) = screenshot("dired-light");
    session.tell(&FromPlugin::Picture { picture: PICTURE, width, height, pixels });
    session.editor.paste(
        "Here is my plan for the columns. The size and the date move to the left, \
                          so the names have more space.",
    );
    assert_picture("view-input", &session.editor.screen(22, WIDTH), size, None);
}

/// While data loads, each view has the same bars in the places of its texts and pictures.
#[test]
fn the_views_that_load_look_as_they_did() {
    let mut session = Session::new(22);
    session.start("chat");
    session.tell(&FromPlugin::Open(View { lines: list_skeleton(WIDTH), ..list() }));
    session.tell(&FromPlugin::Show { view: LIST });
    let size = (720.0, 488.0);
    assert_picture("view-loading-list", &session.editor.screen(22, WIDTH), size, None);

    let mut lines = talk_skeleton(WIDTH);
    lines.truncate(8);
    lines.extend(room().lines);
    session.tell(&FromPlugin::Open(View { lines: lines.clone(), ..room() }));
    session.tell(&FromPlugin::Show { view: ROOM });
    // The light of the current line is behind the area of the picture.
    let picture = lines.iter().position(|line| line.strip.is_some()).unwrap();
    session.press(&vec!["C-p"; lines.len() - picture].join(" "));
    assert_picture("view-loading-chat", &session.editor.screen(22, WIDTH), size, None);
}

#[test]
fn a_chat_with_replies_and_reactions_looks_as_it_did() {
    let mut session = Session::new(22);
    session.start("chat");
    session.tell(&FromPlugin::Open(dinner()));
    session.tell(&FromPlugin::Show { view: ROOM });
    let size = (720.0, 488.0);
    assert_picture("view-chat", &session.editor.screen(22, WIDTH), size, None);

    let choice = |(emoji, name): (&str, &str)| Choice {
        name: name.into(),
        detail: emoji.into(),
        help: String::new(),
    };
    let choices = [
        ("\u{1f44d}", "thumbs up"),
        ("\u{2764}", "heart"),
        ("\u{1f525}", "fire"),
        ("\u{1f601}", "grin"),
        ("\u{1f389}", "party"),
    ];
    session.tell(&FromPlugin::Ask {
        question: QuestionId(1),
        label: "React to \"Of course\": ".into(),
        form: Form::Choice { choices: choices.map(choice).into() },
    });
    session.press("TAB");
    assert_picture("view-react", &session.editor.screen(22, WIDTH), size, None);
}

/// The manifest of a plugin of this repository.
fn manifest(id: &str) -> Manifest {
    let plugins = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins");
    let file = plugin_folder(&plugins, id).unwrap().join("plugin.toml");
    Manifest::read(&fs::read_to_string(file).unwrap()).unwrap()
}

#[test]
fn the_list_of_plugins_looks_as_it_did() {
    let manifests = ["adwaita", "python", "telegram"].map(manifest);
    let plugins = manifests.each_ref().map(|manifest| PluginVersion {
        id: manifest.id.clone(),
        version: "1.0.0".into(),
        sha256: [0; 32],
        file: manifest.code.as_ref().map(|code| format!("/home/a/telegram/target/{}", code.wasm)),
    });
    let mut session = Session { editor: Editor::default(), last: 0 };
    let contents = Contents { manifests: manifests.into(), ..Contents::default() };
    let news = PluginNews::Active { plugins: plugins.into(), contents, message: String::new() };
    session.editor.hear_plugins(news);
    session.editor.set_size(22, WIDTH);
    session.press("M-x l i s t - p l u g i n s RET n n n n RET M-> p p RET");
    let size = (720.0, 488.0);
    assert_picture("plugins", &session.editor.screen(22, WIDTH), size, None);
}

const VISITS: &str = "The visits of each site, with their length in minutes:

    count(visits)

The hours of the south site are missing, so this list is not complete:

    hours(visits)

    plot(visits)

The last week is the longest one.
";

const NOTES: &str = "# Visits

The visits of the north site are longer than those of the south site, and the color #b4552d marks them in \
each plot. The hours of the south site are missing, so the last column of the table stays empty.

The last week is the longest one.
";

/// The marks of the changes and of an error, the selection and the color go over the edges of the rows.
#[test]
fn wrapped_lines_look_as_they_did() {
    const CELLS: usize = 56;
    let mut session = Session { editor: Editor::default(), last: 0 };
    session.editor.set_size(9, CELLS);
    let effects = session.editor.open("/visits.md");
    session.take(effects);
    let (path, text) = ("/visits.md".into(), NOTES.into());
    session.answer(Answer::Opened { file: FileId(0), path, text });
    let start = NOTES.find("last column").unwrap();
    let fault = Fault { start, end: start + 11, is_error: false, message: "Vague".into() };
    let differences = vec![Difference { lines: 2..3, removed: 1 }];
    let file = FileId(0);
    session.editor.hear(Event::Faults { file, index: 0, edits: 0, faults: vec![fault] });
    session.editor.hear(Event::Differences { file, edits: 0, differences });
    session.editor.screen(9, CELLS);
    session.press("down down M-f M-f M-f C-SPC down M-f");
    assert_picture("wrapped", &session.editor.screen(9, CELLS), (560.0, 260.0), None);
}

/// Returns lines with text in the cells 0, 10 and 20.
fn columns(tone: Tone, rows: &[[&str; 3]]) -> Vec<Line> {
    let row = |row: &[&str; 3]| {
        let pieces = [0, 10, 20].into_iter().zip(row).map(|(cell, text)| Piece {
            cell,
            text: (*text).into(),
            tone,
        });
        Line { pieces: pieces.collect(), ..Line::default() }
    };
    rows.iter().map(row).collect()
}

fn blocks() -> Vec<Block> {
    use Tone::{Head, Plain, Quiet, Wrong};
    let below = |line: &str| u32::try_from(VISITS.find(line).unwrap()).unwrap();
    let block = |id, line, lines| Block {
        id: BlockId(id),
        position: below(line),
        lines: Some(lines),
        is_old: false,
        is_folded: false,
    };
    let mut table = columns(Head, &[["site", "count", "mean"]]);
    table.extend(columns(Plain, &[["north", "612", "41.5"], ["south", "592", "38.2"]]));
    let mut failed = columns(Quiet, &[["18 more lines", "", ""]]);
    failed.extend(columns(Wrong, &[["The column hours does not exist", "", ""]]));
    let strip = |row| Strip { picture: PICTURE, cell: 0, width: 24, height: 5, row };
    let plot = (0..5).map(|row| Line { strip: Some(strip(row)), ..Line::default() }).collect();
    vec![
        block(1, "    count", table),
        block(2, "    hours", failed),
        Block { is_old: true, ..block(3, "    plot", plot) },
        Block { is_folded: true, ..block(4, "The last", columns(Plain, &[["", "", ""]; 5])) },
    ]
}

#[test]
fn the_additions_of_a_plugin_to_a_file_look_as_they_did() {
    let mut session = Session::new(40);
    let effects = session.editor.open("/visits.md");
    session.take(effects);
    let (path, text) = ("/visits.md".into(), VISITS.into());
    session.answer(Answer::Opened { file: FileId(0), path, text });
    session.press("down down down down");
    session.start("count");
    let ([width, height], pixels) = screenshot("dired-light");
    let document = DocumentId(0);
    let mut lines = columns(Tone::Head, &[["site", "minutes", "date"]]);
    lines.extend(columns(Tone::Plain, &[["north", "43", "2026-12-01"]]));
    lines.extend(columns(Tone::Differs, &[["south", "39", "2026-12-02"]]));
    lines.extend(columns(Tone::Plain, &[["south", "36", "2026-12-02"]]));
    let table = View { name: "*visits*".into(), status: "1204 rows".into(), lines, ..list() };
    let (state, note) = ("run".into(), "1 outdated".into());
    for message in [
        FromPlugin::Picture { picture: PICTURE, width, height, pixels },
        FromPlugin::Blocks { document, changes: 0, blocks: blocks() },
        FromPlugin::DocumentStatus { document, state, note },
        FromPlugin::OpenBelow(table),
        FromPlugin::Peek { view: LIST },
    ] {
        session.tell(&message);
    }
    let screen = session.editor.screen(40, WIDTH);
    assert_picture("blocks", &screen, (720.0, 848.0), None);
}
