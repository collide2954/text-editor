//! What a real language server knows about a small project.
#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod shared;

use std::fs;
use std::ops::Range;
use std::path::Path;
use std::process::Command;
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Condvar, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use tempfile::TempDir;
use text_editor_protocol::{
    Answer, Call, Entry, Event, FileChange, FileId, Form, Kind, Passage, Problem, Reference, Reply,
    Request, ServerId, ServerState, Service, Signature, Span, Spot,
};
use text_editor_text::{Change, Edit, Text};
use text_editor_window::{Connection, News};

/// Long enough for a server that reads the standard library for the first time.
const LONG: Duration = Duration::from_secs(120);
const MAIN: FileId = FileId(0);

/// How many servers can still start. Each one reads the standard library, and with all of them at
/// once a busy computer takes minutes.
static FREE: Mutex<usize> = Mutex::new(2);
static FREED: Condvar = Condvar::new();

struct Turn;

impl Turn {
    fn take() -> Self {
        let free = FREE.lock().unwrap_or_else(PoisonError::into_inner);
        let mut free = FREED.wait_while(free, |free| *free == 0).unwrap();
        *free -= 1;
        Self
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        *FREE.lock().unwrap_or_else(PoisonError::into_inner) += 1;
        FREED.notify_one();
    }
}

struct Session {
    folder: TempDir,
    connection: Connection,
    news: Receiver<News>,
    next: u64,
    /// What the host told the user, for a test that fails.
    notices: Vec<String>,
    /// The last field, so that the server has ended before the next one starts.
    _turn: Turn,
}

impl Session {
    /// Opens `src/main.rs` of a new project with these files, and allows the language server. It
    /// is `None` on a computer without one.
    fn open(files: &[(&str, &str)]) -> Option<Self> {
        let version = Command::new("rust-analyzer").arg("--version").output();
        if !version.is_ok_and(|output| output.status.success()) {
            eprintln!("skipped, because rust-analyzer does not run here");
            return None;
        }
        let turn = Turn::take();
        let folder = tempfile::tempdir().unwrap();
        fs::create_dir(folder.path().join("src")).unwrap();
        let package = "[package]\nname = \"small\"\nversion = \"0.1.0\"\nedition = \"2024\"\n";
        fs::write(folder.path().join("Cargo.toml"), package).unwrap();
        for (name, text) in files {
            fs::write(folder.path().join(name), text).unwrap();
        }
        let mut host = Command::new(env!("CARGO_BIN_EXE_text-editor-host"));
        host.env("TEXT_EDITOR_DATA", folder.path().join("data"));
        let (sender, news) = channel();
        let connection = Connection::start(
            || Ok(host),
            move |news| {
                let _ = sender.send(news);
            },
        );
        let mut session =
            Self { folder, connection, news, next: 1, notices: Vec::new(), _turn: turn };
        for call in shared::bring(&shared::rust()) {
            session.ask(call).unwrap();
        }
        session.ask(Call::Open { path: session.path("src/main.rs") }).unwrap();
        Some(session)
    }

    fn path(&self, name: &str) -> String {
        shown(&self.folder.path().join(name))
    }

    fn send(&mut self, call: Call) -> u64 {
        let id = self.next;
        self.next += 1;
        self.connection.send(Request { id, call });
        id
    }

    fn wait_for(&mut self, id: u64) -> Result<Answer, Problem> {
        loop {
            match self.news.recv_timeout(LONG).unwrap() {
                News::Reply(reply) if reply.id == id => return reply.result,
                News::Event(Event::Notice(notice)) => self.notices.push(notice),
                News::Reply(Reply { .. }) | News::Event(_) => {}
                News::Closed(reason) => panic!("{reason}"),
            }
        }
    }

    fn ask(&mut self, call: Call) -> Result<Answer, Problem> {
        let id = self.send(call);
        self.wait_for(id)
    }

    /// Asks until the answer fits, since the server knows more and more while it reads the project.
    fn ask_until(&mut self, call: &Call, fits: impl Fn(&Answer) -> bool) -> Answer {
        let start = Instant::now();
        loop {
            match self.ask(call.clone()) {
                Ok(answer) if fits(&answer) => return answer,
                result => assert!(start.elapsed() < LONG, "{result:?}, {:?}", self.notices),
            }
            thread::sleep(Duration::from_millis(50));
        }
    }

    fn allow(&mut self) {
        assert_eq!(
            self.ask(Call::Allow { plugin: "rust".into(), programs: vec!["rust-analyzer".into()] }),
            Ok(Answer::Done)
        );
        let folder = self.path("");
        assert_eq!(self.ask(shared::trust(self.folder.path())), Ok(Answer::Path(folder)));
    }
}

fn shown(path: &Path) -> String {
    dunce::canonicalize(path).unwrap().to_str().unwrap().to_owned()
}

/// The position after a part of a text.
fn after(text: &str, part: &str) -> usize {
    text[..text.find(part).unwrap() + part.len()].chars().count()
}

fn is_titled(answer: &Answer, line: &str) -> bool {
    matches!(answer, Answer::Description { title, .. } if title == line)
}

/// The entry with a name in front, with the number of its list and its place there.
fn entry(answer: &Answer, name: &str, detail: &str) -> Option<(u64, usize, Entry)> {
    let Answer::Entries { list, entries } = answer else { return None };
    let fits = |entry: &Entry| entry.label.starts_with(name) && entry.detail.contains(detail);
    let index = entries.iter().position(fits)?;
    Some((*list, index, entries[index].clone()))
}

#[test]
fn a_server_has_to_run_before_it_answers() {
    let text = "fn main() {}\n";
    let Some(mut session) = Session::open(&[("src/main.rs", text)]) else { return };
    let describe = Call::Describe { file: MAIN, position: 4 };
    assert_eq!(session.ask(describe.clone()), Err(Problem::NoServer));
    session.allow();
    assert_eq!(session.ask(describe.clone()), Err(Problem::NoServer));
    session.ask_until(&describe, |answer| is_titled(answer, "fn main()"));
    let unknown = Call::Describe { file: FileId(9), position: 0 };
    assert_eq!(session.ask(unknown), Err(Problem::UnknownFile));
}

#[test]
fn the_window_knows_when_the_server_has_read_the_project() {
    let Some(mut session) = Session::open(&[("src/main.rs", "fn main() {}\n")]) else { return };
    let program = || "rust-analyzer".to_owned();
    let wait = |session: &Session, wanted: &Event| loop {
        match session.news.recv_timeout(LONG).unwrap() {
            News::Event(event) if event == *wanted => break,
            News::Closed(reason) => panic!("{reason}"),
            _ => {}
        }
    };
    let service = |service| Event::Service { file: MAIN, index: 0, program: program(), service };
    let state = |state| Event::ServerState { server: ServerId(1), state };
    session.send(Call::Allow { plugin: "rust".into(), programs: vec![program()] });
    wait(&session, &service(Service::NotTrusted));
    session.send(shared::trust(session.folder.path()));
    wait(&session, &service(Service::Server(ServerId(1))));
    for expected in [ServerState::Ready, ServerState::Loading, ServerState::Ready] {
        wait(&session, &state(expected));
    }
}

#[test]
fn a_description_has_the_type_and_the_documentation() {
    let text = "/// Says *what* to do in a [`Vec`].\n///\n/// ```\n/// act(1);\n/// ```\n\
        fn act(way: u8) -> Vec<u8> {\n    vec![way]\n}\n\nfn main() {\n    let é = act(1);\n}\n";
    let Some(mut session) = Session::open(&[("src/main.rs", text)]) else { return };
    session.allow();
    let describe = |part| Call::Describe { file: MAIN, position: after(text, part) };
    session.ask_until(&describe("let é"), |answer| is_titled(answer, "let é: Vec<u8>"));
    let Ok(Answer::Description { title, text }) = session.ask(describe("= ac")) else {
        panic!("no description")
    };
    assert_eq!(title, "fn act(way: u8) -> Vec<u8>");
    let passage = |text: &str, form, name: Option<Range<usize>>| Passage {
        text: text.into(),
        form,
        names: name.into_iter().collect(),
    };
    let expected = [
        passage("Says what to do in a Vec.", Form::Text, Some(21..24)),
        Passage::default(),
        passage("act(1);", Form::Code, None),
    ];
    assert!(text.ends_with(&expected), "{text:?}");
    let mut colors = |path: &str| {
        let call = Call::Color { path: path.into(), code: vec![title.clone()] };
        let Ok(Answer::Colors(colors)) = session.ask(call) else { panic!("no colors") };
        colors
    };
    // The file of the path can be missing.
    let keyword = Span { start: 0, end: 2, kind: Kind::Keyword };
    assert_eq!(colors("/missing/file.rs")[0][0][0], keyword);
    assert_eq!(colors("/missing/file.unknown"), Vec::<Vec<Vec<Span>>>::new());
    let nothing = Answer::Description { title: String::new(), text: Vec::new() };
    // The server can be busy again, and then it says so.
    session.ask_until(&describe("{\n "), |answer| *answer == nothing);
}

#[test]
fn a_definition_can_be_in_an_open_file_on_the_disk_or_in_the_standard_library() {
    let text = "mod other;\n\nfn main() {\n    let é = other::act();\n    é.push(2);\n}\n";
    let other = "// é 🦀\r\npub fn act() -> Vec<u8> {\r\n    Vec::new()\r\n}\r\n";
    let files = [("src/main.rs", text), ("src/other.rs", other)];
    let Some(mut session) = Session::open(&files) else { return };
    session.allow();
    let define = |part| Call::Define { file: MAIN, position: after(text, part) };
    let has_spots = |answer: &Answer| matches!(answer, Answer::Spots(spots) if !spots.is_empty());
    let Answer::Spots(spots) = session.ask_until(&define("é.pu"), has_spots) else {
        panic!("no spots")
    };
    assert!(spots[0].path.ends_with("mod.rs"), "{spots:?}");
    let library = fs::read_to_string(&spots[0].path).unwrap();
    let there: String = library.chars().skip(spots[0].position).take(5).collect();
    assert_eq!(there, "push(");
    let Ok(Answer::Opened { file, .. }) = session.ask(Call::Open { path: spots[0].path.clone() })
    else {
        panic!("not opened")
    };
    let describe = Call::Describe { file, position: spots[0].position };
    session.ask_until(&describe, |answer| is_titled(answer, "pub fn push(&mut self, value: T)"));

    let path = session.path("src/other.rs");
    let position = after(&other.replace("\r\n", "\n"), "pub fn ");
    let there = Answer::Spots(vec![Spot { path: path.clone(), position }]);
    assert_eq!(session.ask(define("other::a")), Ok(there));
    let Ok(Answer::Opened { file, path: opened, .. }) = session.ask(Call::Open { path }) else {
        panic!("not opened")
    };
    let change = Change::new(vec![Edit::new(0..0, "🦀\n")]).unwrap();
    session.send(Call::Edit { file, change });
    let there = Answer::Spots(vec![Spot { path: opened, position: position + 2 }]);
    session.ask_until(&define("other::a"), |answer| *answer == there);

    let here = Spot { path: session.path("src/main.rs"), position: after(text, "let ") };
    assert_eq!(session.ask(define("\n    é")), Ok(Answer::Spots(vec![here])));
}

#[test]
fn a_file_gets_its_usual_form_unless_it_has_an_error() {
    let text = "// é 🦀\nfn main( ) { let é=1 ;\n\n\n\n drop( é ) }";
    let Some(mut session) = Session::open(&[("src/main.rs", text)]) else { return };
    session.allow();
    let is_change =
        |answer: &Answer| matches!(answer, Answer::Change(change) if !change.is_empty());
    let format = Call::Format { file: MAIN, imports: true };
    let Answer::Change(change) = session.ask_until(&format, is_change) else { panic!("no change") };
    let mut text = Text::from(text);
    change.apply(&mut text).unwrap();
    assert_eq!(text.to_string(), "// é 🦀\nfn main() {\n    let é = 1;\n\n    drop(é)\n}\n");
    session.send(Call::Edit { file: MAIN, change });
    let is_same = |answer: &Answer| *answer == Answer::Change(Change::default());
    session.ask_until(&format, is_same);
    let change = Change::new(vec![Edit::new(0..0, "fn (\n")]).unwrap();
    session.send(Call::Edit { file: MAIN, change });
    session.ask_until(&format, is_same);
}

#[test]
fn a_rename_changes_each_file_that_has_the_name() {
    let text = "mod other;\n\nfn main() {\n    let é = other::act();\n    drop(é);\n}\n";
    let other = "// é 🦀\r\npub fn act() -> u8 {\r\n    1\r\n}\r\n";
    let files = [("src/main.rs", text), ("src/other.rs", other)];
    let Some(mut session) = Session::open(&files) else { return };
    session.allow();
    let rename = |part, name: &str| Call::Rename {
        file: MAIN,
        position: after(text, part),
        name: name.into(),
    };
    // The first answer is whole, also while the server still reads the project.
    let Answer::Changes(changes) = session.ask_until(&rename("other::a", "größe"), |_| true)
    else {
        panic!("no changes")
    };
    assert_eq!(changes.len(), 2);
    let other = other.replace("\r\n", "\n");
    for (change, (name, text)) in
        changes.iter().zip([("src/main.rs", text), ("src/other.rs", &other)])
    {
        assert_eq!(change.path, session.path(name));
        let mut new = Text::from(text);
        change.change.apply(&mut new).unwrap();
        assert_eq!(new.to_string(), text.replace("act", "größe"));
    }
    let refused = session.ask(rename("other::a", "1 2"));
    assert!(matches!(refused, Err(Problem::System(_))), "{refused:?}");
    let Err(Problem::System(reason)) = session.ask(rename("mod o", "new")) else {
        panic!("a file was renamed")
    };
    assert!(reason.contains("needs a file operation"), "{reason}");
}

/// Asks for the code actions at the start of `part`, and returns the change of the one whose title
/// contains `title`.
fn act(session: &mut Session, text: &str, part: &str, title: &str) -> FileChange {
    let start = after(text, part) - part.chars().count();
    let ask = Call::Actions { file: MAIN, range: start..start };
    let find = |answer: &Answer| {
        let Answer::Actions(actions) = answer else { return None };
        actions.iter().find(|action| action.title.contains(title)).map(|action| action.id)
    };
    let answer = session.ask_until(&ask, |answer| find(answer).is_some());
    let act = Call::Act { file: MAIN, action: find(&answer).unwrap() };
    let Ok(Answer::Changes(changes)) = session.ask(act) else { panic!("no changes") };
    let [change] = changes.try_into().unwrap();
    change
}

#[test]
fn an_action_imports_a_name_and_another_adds_the_arms_of_a_match() {
    let text = "// é 🦀\nenum A {\n    One,\n    Two(u8),\n}\n\nfn main() {\n    \
                let map = HashMap::<u8, u8>::new();\n    match A::Two(1) {}\n}\n";
    let Some(mut session) = Session::open(&[("src/main.rs", text)]) else { return };
    session.allow();
    let imports = act(&mut session, text, "HashMap", "Import `std::collections::HashMap`");
    assert_eq!(imports.path, session.path("src/main.rs"));
    let mut new = Text::from(text);
    imports.change.apply(&mut new).unwrap();
    assert!(new.to_string().contains("use std::collections::HashMap;\n"), "{new}");
    let arms = act(&mut session, text, "match", "match arms");
    let mut new = Text::from(text);
    arms.change.apply(&mut new).unwrap();
    let new = new.to_string();
    assert!(new.contains("A::One => ") && new.contains("A::Two(_) => "), "{new}");
}

#[test]
fn the_references_of_a_name_are_in_each_file() {
    let text =
        "mod other;\n\nfn main() {\n    // é 🦀\n    let é = other::act();\n    drop(é);\n}\n";
    let other = "// é 🦀\r\npub fn act() -> u8 {\r\n    1\r\n}\r\n";
    let files = [("src/main.rs", text), ("src/other.rs", other)];
    let Some(mut session) = Session::open(&files) else { return };
    session.allow();
    let ask = Call::References { file: MAIN, position: after(text, "other::a") };
    let has_both =
        |answer: &Answer| matches!(answer, Answer::References(found) if found.len() == 2);
    let Answer::References(mut found) = session.ask_until(&ask, has_both) else {
        panic!("no references")
    };
    found.sort_by(|one, other| one.spot.path.cmp(&other.spot.path));
    let reference = |name: &str, text: &str, part: &str, line, content: &str| Reference {
        spot: Spot { path: session.path(name), position: after(text, part) },
        line,
        text: content.into(),
    };
    let other = other.replace("\r\n", "\n");
    let expected = [
        reference("src/main.rs", text, "other::", 4, "let é = other::act();"),
        reference("src/other.rs", &other, "pub fn ", 1, "pub fn act() -> u8 {"),
    ];
    assert_eq!(found, expected);
}

#[test]
fn the_symbols_of_a_file_and_of_the_project_are_found() {
    let text = "mod other;\n\nstruct Point {\n    é: u8,\n}\n\nimpl Point {\n    fn act() {}\n}\n\nfn main() {}\n";
    let other = "// é 🦀\r\npub fn act_twice() {}\r\npub struct Active;\r\n";
    let files = [("src/main.rs", text), ("src/other.rs", other)];
    let Some(mut session) = Session::open(&files) else { return };
    session.allow();
    let is_list =
        |answer: &Answer| matches!(answer, Answer::Symbols { symbols, .. } if !symbols.is_empty());
    let answer = session.ask_until(&Call::Symbols { file: MAIN }, is_list);
    let Answer::Symbols { symbols, .. } = answer else { unreachable!() };
    let found: Vec<_> = symbols
        .iter()
        .map(|symbol| (symbol.name.as_str(), symbol.kind.as_str(), symbol.container.as_str()))
        .collect();
    let expected = [
        ("other", "module", ""),
        ("Point", "struct", ""),
        ("é", "field", "Point"),
        ("impl Point", "", ""),
        ("act", "function", "impl Point"),
        ("main", "function", ""),
    ];
    assert_eq!(found, expected);
    assert_eq!((symbols[4].spot.position, symbols[4].line), (after(text, "    fn "), 7));

    let ask = Call::ProjectSymbols { file: MAIN, query: "act".into() };
    let has_all =
        |answer: &Answer| matches!(answer, Answer::Symbols { symbols, .. } if symbols.len() == 3);
    let Answer::Symbols { root, symbols } = session.ask_until(&ask, has_all) else {
        unreachable!()
    };
    let main = session.path("src/main.rs");
    assert_eq!(Path::new(&main).ancestors().nth(2), Some(Path::new(&root)));
    let names: Vec<_> = symbols.iter().map(|symbol| symbol.name.as_str()).collect();
    assert_eq!(names[0], "act");
    let twice = symbols.iter().find(|symbol| symbol.name == "act_twice").unwrap();
    let position = after(&other.replace("\r\n", "\n"), "pub fn ");
    assert_eq!(twice.spot, Spot { path: session.path("src/other.rs"), position });
    assert_eq!((twice.line, twice.kind.as_str()), (1, "function"));
}

#[test]
fn the_syntax_nodes_grow_from_a_name_to_the_file() {
    let text = "// é 🦀\nfn main() {\n    drop(1 + 23);\n}\n";
    let Some(mut session) = Session::open(&[("src/main.rs", text)]) else { return };
    session.allow();
    let ask = Call::SyntaxNodes { file: MAIN, positions: vec![after(text, "+ 2")] };
    let answer = session.ask_until(&ask, |answer| matches!(answer, Answer::SyntaxNodes(_)));
    let Answer::SyntaxNodes(nodes) = answer else { unreachable!() };
    let all: Vec<char> = text.chars().collect();
    let parts: Vec<String> =
        nodes[0].iter().map(|node| all[node.clone()].iter().collect()).collect();
    let places = ["23", "1 + 23", "(1 + 23)", "drop(1 + 23)", "drop(1 + 23);"].iter().map(|part| {
        parts.iter().position(|other| other == part).unwrap_or_else(|| panic!("{part}: {parts:?}"))
    });
    assert!(places.is_sorted(), "{parts:?}");
    assert_eq!(parts.last().unwrap(), text);
}

#[test]
fn a_call_shows_its_signature_with_the_current_parameter() {
    let text = "// é 🦀\nfn b(a: u8, b: &str) {}\n\nfn main() {\n    b(1, \"é\");\n}\n";
    let Some(mut session) = Session::open(&[("src/main.rs", text)]) else { return };
    session.allow();
    let sign = |part| Call::Signature { file: MAIN, position: after(text, part) };
    let label = "fn b(a: u8, b: &str)";
    let marked = |parameter: &str| {
        let start = after(label, parameter) - parameter.chars().count();
        let parameter = start..start + parameter.chars().count();
        Answer::Signature(Some(Signature { label: label.into(), parameter }))
    };
    session.ask_until(&sign("\n    b("), |answer| *answer == marked("a: u8"));
    // The server can be busy again, and then it says so.
    session.ask_until(&sign("1, \"é"), |answer| *answer == marked("b: &str"));
    session.ask_until(&sign("main()"), |answer| *answer == Answer::Signature(None));
}

#[test]
fn a_method_is_completed_with_its_places() {
    let text = "// é 🦀\nfn main() {\n    let mut é = vec![1];\n    é.ins\n}\n";
    let Some(mut session) = Session::open(&[("src/main.rs", text)]) else { return };
    session.allow();
    let position = after(text, "é.ins");
    let complete = Call::Complete { file: MAIN, position };
    let has_entry = |answer: &Answer| entry(answer, "insert", "").is_some();
    let answer = session.ask_until(&complete, has_entry);
    let (_, _, entry) = entry(&answer, "insert", "").unwrap();
    assert_eq!((entry.filter.as_str(), entry.range), ("insert", position - 3..position));
    assert_eq!(entry.text, "insert(index, element);");
    assert_eq!(entry.stops, [7..12, 14..21, 23..23]);
    assert!(entry.detail.contains("fn(&mut self, usize, T)"), "{answer:?}");
}

#[test]
fn an_entry_brings_its_import_while_the_user_types_on() {
    let text = "fn main() {\n    let a = HashM\n}\n";
    let Some(mut session) = Session::open(&[("src/main.rs", text)]) else { return };
    session.allow();
    let position = after(text, "HashM");
    let detail = "std::collections::HashMap";
    let complete = Call::Complete { file: MAIN, position };
    let answer = session.ask_until(&complete, |answer| entry(answer, "HashMap", detail).is_some());
    let (list, index, _) = entry(&answer, "HashMap", detail).unwrap();
    let import = Call::Import { file: MAIN, list, entry: index };
    let type_in = |position: usize, text: &str| {
        let change = Change::new(vec![Edit::new(position..position, text)]).unwrap();
        Call::Edit { file: MAIN, change }
    };
    let expected =
        Change::new(vec![Edit::new(0..0, "use std::collections::HashMap;\n\n")]).unwrap();
    // The first look for an import can take longer than its limit.
    session.ask_until(&import, |answer| *answer == Answer::Change(expected.clone()));
    let first = session.send(import.clone());
    session.send(type_in(position, "a"));
    let second = session.send(import);
    session.send(type_in(position + 1, "p::new();"));
    assert_eq!(session.wait_for(first), Ok(Answer::Change(expected.clone())));
    assert_eq!(session.wait_for(second), Ok(Answer::Change(expected)));
    let old = Call::Import { file: MAIN, list: list + 100, entry: 0 };
    assert_eq!(session.ask(old), Err(Problem::Outdated));
}
