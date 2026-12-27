//! The program against a real host with a real project.
//!
//! It needs cargo, rust-analyzer and Git. This command also builds the host:
//! `cargo test -p text-editor -p text-editor-host slice -- --ignored`

use std::env;
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{Receiver, channel};
#[cfg(unix)]
use std::thread;
use std::time::{Duration, Instant};

use iced::Size;
#[cfg(unix)]
use iced::futures::executor::block_on_stream;
#[cfg(unix)]
use iced_test::runtime::{Action, task::into_stream};
use tempfile::TempDir;
use text_editor_plugin::pack_folder;
use text_editor_window::{
    Connection, DiffKind, DocumentationPane, Editor, Effect, Key, Kind, News, PluginNews, Plugins,
    Row, Screen, Settings,
};

use crate::options::Options;
use crate::page::{
    DARK, LIGHT, Look,
    tests::{simulator, theme},
};
#[cfg(unix)]
use crate::{App, Input, Message};

const LONG: Duration = Duration::from_secs(60);

/// The host that cargo built, in a folder above this test.
fn host() -> PathBuf {
    let test = env::current_exe().unwrap();
    let name = format!("text-editor-host{}", env::consts::EXE_SUFFIX);
    let host = test.ancestors().map(|folder| folder.join(&name)).find(|host| host.is_file());
    host.expect("the host is not built")
}

struct Session {
    editor: Editor,
    connection: Connection,
    plugins: Plugins,
    news: Receiver<Heard>,
    _data: TempDir,
}

enum Heard {
    Host(News),
    Plugins(PluginNews),
}

/// A project with Git, in a folder of its own.
struct Project(TempDir);

impl Project {
    fn new() -> Self {
        let project = Self(tempfile::tempdir().unwrap());
        project.run("cargo init --quiet --vcs git --name slice");
        project.run("git config user.name Test");
        project.run("git config user.email test@example.com");
        project.run("git config commit.gpgsign false");
        project.run("git add -A");
        project.run("git commit --quiet --message Start");
        project
    }

    /// Runs a program in the folder of the project and returns what it prints.
    fn run(&self, line: &str) -> String {
        let mut words = line.split(' ');
        let mut command = Command::new(words.next().unwrap());
        let output = command.args(words).current_dir(self.0.path()).output().unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    }

    fn read(&self, file: &str) -> String {
        fs::read_to_string(self.0.path().join(file)).unwrap()
    }

    fn open(&self, file: &str) -> Session {
        let (mut session, _) = self.open_without_trust(file);
        session.press("C-c y");
        session
    }

    /// Opens a file up to the question about its project, and returns the screen with it.
    fn open_without_trust(&self, file: &str) -> (Session, Screen) {
        let mut session = self.start(file);
        session.wait("open", |screen| screen.mode.name == file.rsplit('/').next().unwrap());
        session.wait("question", |screen| screen.bottom.contains("to run rust-analyzer"));
        session.press("C-c y");
        let is_asked = |screen: &Screen| screen.bottom.starts_with("Trust the project");
        let screen = session.wait("trust", is_asked);
        (session, screen)
    }

    /// Opens a file or a folder without a wait for it.
    fn start(&self, file: &str) -> Session {
        let data = tempfile::tempdir().unwrap();
        let package = data.path().join("rust.tar.gz");
        fs::write(&package, pack_folder(Path::new("../../plugins/languages/rust")).unwrap().1)
            .unwrap();
        let options = Options { host: Some(host()), ..Options::default() };
        let (sender, news) = channel();
        let own_sender = sender.clone();
        let settings = Settings::new(&data.path().join("settings"));
        let (plugins, active) =
            Plugins::start(data.path(), settings, Some(&package), move |news| {
                let _ = own_sender.send(Heard::Plugins(news));
            });
        let (folder, bin) = (data.path().join("host"), data.path().join("bin"));
        let connection = Connection::start(
            move || {
                let mut command = options.host_command()?;
                command.env("TEXT_EDITOR_DATA", folder).env("TEXT_EDITOR_BIN", bin);
                Ok(command)
            },
            move |news| {
                let _ = sender.send(Heard::Host(news));
            },
        );
        let editor = Editor::default();
        let mut session = Session { editor, connection, plugins, news, _data: data };
        let effects = session.editor.set_plugins(active.plugins);
        session.perform(effects);
        session.editor.set_size(30, 96);
        let effects = session.editor.open(self.0.path().join(file).to_str().unwrap());
        session.perform(effects);
        session
    }
}

/// Draws a screen into the folder for pictures, if there is one.
fn draw(screen: &Screen, name: &str) {
    draw_in(screen, name, DARK);
}

fn draw_in(screen: &Screen, name: &str, look: &Look) {
    let mut window = simulator(screen, look, Size::new(830.0, 648.0));
    let picture = window.snapshot(&theme(look)).unwrap();
    if let Ok(folder) = env::var("TEXT_EDITOR_PICTURES") {
        picture.matches_image(format!("{folder}/{name}.png")).unwrap();
    }
}

fn draw_both(screen: &Screen, name: &str) {
    draw_in(screen, &format!("{name}-dark"), DARK);
    draw_in(screen, &format!("{name}-light"), LIGHT);
}

impl Session {
    fn perform(&self, effects: Vec<Effect>) {
        for effect in effects {
            match effect {
                Effect::Send(request) => self.connection.send(request),
                Effect::Plugins(job) => self.plugins.send(job),
                _ => {}
            }
        }
    }

    fn press(&mut self, keys: &str) {
        for key in keys.split(' ') {
            let effects = self.editor.press(key.parse().unwrap());
            self.perform(effects);
        }
    }

    fn write(&mut self, text: &str) {
        for character in text.chars() {
            let effects = self.editor.press(Key::character(character));
            self.perform(effects);
        }
    }

    fn screen(&mut self) -> Screen {
        self.editor.screen(30, 90)
    }

    /// Handles the news of the host until the screen is as expected.
    fn wait(&mut self, what: &str, is_done: impl Fn(&Screen) -> bool) -> Screen {
        let start = Instant::now();
        loop {
            let screen = self.screen();
            if is_done(&screen) {
                println!("{what}: {} ms", start.elapsed().as_millis());
                return screen;
            }
            let left = LONG.saturating_sub(start.elapsed());
            assert!(self.hear(left), "{what}: {screen:#?}");
        }
    }

    /// Asks each second until the screen is as expected, because a language server needs a while
    /// before it knows a project.
    fn ask(
        &mut self,
        what: &str,
        ask: impl Fn(&mut Self),
        is_done: impl Fn(&Screen) -> bool,
    ) -> Screen {
        let start = Instant::now();
        loop {
            ask(self);
            let asked = Instant::now();
            loop {
                let screen = self.screen();
                if is_done(&screen) {
                    println!("{what}: {} ms", start.elapsed().as_millis());
                    return screen;
                }
                assert!(start.elapsed() < LONG, "{what}: {screen:#?}");
                if !self.hear(Duration::from_secs(1).saturating_sub(asked.elapsed())) {
                    break;
                }
            }
        }
    }

    /// Handles the next news of the host, and says whether there was any in time.
    fn hear(&mut self, limit: Duration) -> bool {
        match self.news.recv_timeout(limit) {
            Ok(Heard::Host(News::Reply(reply))) => {
                let effects = self.editor.receive(reply);
                self.perform(effects);
            }
            Ok(Heard::Host(News::Event(event))) => {
                let effects = self.editor.hear(event);
                self.perform(effects);
            }
            Ok(Heard::Host(News::Closed(reason))) => panic!("{reason}"),
            Ok(Heard::Plugins(news)) => {
                let effects = self.editor.hear_plugins(news);
                self.perform(effects);
            }
            Err(_) => return false,
        }
        true
    }
}

fn terminal_text(screen: &Screen) -> String {
    let grid = screen.terminal.as_ref().map(|terminal| &terminal.grid);
    let runs = grid.into_iter().flat_map(|grid| grid.rows.iter().flatten());
    runs.map(|run| run.text.as_str()).collect::<Vec<_>>().join(" ")
}

#[test]
#[ignore = "it needs a built host and rust-analyzer"]
fn a_rust_file_goes_from_an_error_to_a_commit() {
    let project = Project::new();
    let (mut session, screen) = project.open_without_trust("src/main.rs");
    draw_both(&screen, "slice-trust");
    session.press("C-c y");
    session.wait("colors", |screen| {
        let mut parts = screen.rows[0].parts.iter();
        parts.any(|part| part.text == "fn" && part.kind == Some(Kind::Keyword))
    });

    session.press("C-e RET");
    session.write("let a: u8 = \"one\";");
    session.press("C-x C-s");
    let screen = session.wait("error of rust-analyzer", |screen| screen.mode.errors > 0);
    println!("  {}", screen.bottom);
    draw(&screen, "slice-error");

    session.press("DEL DEL DEL DEL DEL DEL");
    session.write("1;");
    session.press("RET");
    session.write("println!(\"{a}\");");
    session.press("C-x C-s");
    session.wait("save", |screen| screen.bottom.starts_with("Saved"));
    session.wait("no error", |screen| screen.mode.errors == 0 && screen.mode.signs == "U:---");
    session.press("C-x v a");
    session.wait("stage", |screen| screen.bottom.starts_with("Staged"));
    session.press("C-x v c");
    session.write("Print a number");
    session.press("RET");
    session.wait("commit", |screen| screen.bottom.starts_with("Committed"));

    session.press("C-x t");
    session.write("cargo check --color always");
    session.press("RET");
    let screen =
        session.wait("cargo check", |screen| terminal_text(screen).contains("target(s) in"));
    draw(&screen, "slice-terminal");
    session.press("C-x C-j");
    let screen = session.wait("output as text", |screen| screen.documentation.is_some());
    draw(&screen, "slice-output");
    let lines = screen.documentation.unwrap().lines();
    assert!(lines.iter().any(|line| line.contains("cargo check --color always")), "{lines:?}");
    assert!(lines.iter().any(|line| line.contains("target(s) in")), "{lines:?}");
    session.press("q");
    assert!(session.screen().terminal.is_some_and(|pane| pane.is_active));

    assert_eq!(project.run("git log -1 --format=%s"), "Print a number");
    assert_eq!(project.run("git status --short src"), "");
}

const MAIN: &str = "mod numbers;\n\nfn main() {\n    println!(\"{}\", numbers::double(2));\n}\n";
const NUMBERS: &str =
    "/// Gives twice the number.\npub fn double(number: u8) -> u8 {\n    number * 2\n}\n";

fn has_line(screen: &Screen, line: &str) -> bool {
    screen.rows.iter().any(|row| row.text() == line)
}

#[test]
#[ignore = "it needs a built host and rust-analyzer"]
fn a_language_server_helps_with_names() {
    let project = Project::new();
    for (file, text) in [("src/main.rs", MAIN), ("src/numbers.rs", NUMBERS)] {
        fs::write(project.0.path().join(file), text).unwrap();
    }
    let files_with_new_name = || {
        let files = ["src/main.rs", "src/numbers.rs"].into_iter();
        files.filter(|file| project.read(file).contains("twice(")).count()
    };
    let mut session = project.open("src/main.rs");

    session.press("down down down end left left left left left left");
    let rest = |session: &mut Session| {
        let effects = session.editor.resting().map_or_default(|here| session.editor.describe(here));
        session.perform(effects);
    };
    let screen = session.ask("type", rest, |screen| screen.bottom.contains("fn double"));
    draw(&screen, "slice-type");
    session.press("C-h .");
    let screen = session.wait("documentation", |screen| {
        let mut lines = screen.documentation.iter().flat_map(DocumentationPane::lines);
        lines.any(|line| line.contains("Gives twice the number."))
    });
    draw(&screen, "slice-documentation");
    session.press("q");

    session.press("M-.");
    let screen = session.wait("definition", |screen| screen.mode.name == "numbers.rs");
    assert_eq!(screen.mode.place, Some((2, 8)));
    session.press("M-,");
    assert_eq!(session.screen().mode.name, "main.rs");

    session.press("C-c r DEL DEL DEL DEL DEL DEL");
    session.write("twice");
    session.press("RET");
    session.wait("rename", |screen| screen.bottom == "Renamed in 2 files");
    assert_eq!(files_with_new_name(), 0);
    session.press("C-x s");
    session.wait("save of all", |screen| screen.bottom == "Saved 2 files");
    assert_eq!(files_with_new_name(), 2);

    session.press("up end RET");
    session.write("let _map = HashM");
    let is_map = |entry: &(String, String)| entry.0.starts_with("HashMap");
    let again = |session: &mut Session| session.press("C-g DEL M");
    let screen = session.ask("names", again, |screen| {
        screen.list.as_ref().is_some_and(|list| list.entries.iter().any(is_map))
    });
    draw(&screen, "slice-names");
    let list = screen.list.unwrap();
    for _ in 0..list.entries.iter().position(is_map).unwrap() {
        session.press("C-n");
    }
    session.press("TAB");
    session.wait("import", |screen| has_line(screen, "use std::collections::HashMap;"));

    session.write("::<u8,u8>::new( );");
    session.press("C-x C-s");
    let screen = session.wait("usual form", |screen| screen.bottom.starts_with("Saved"));
    assert!(has_line(&screen, "    let _map = HashMap::<u8, u8>::new();"), "{screen:#?}");
    draw(&screen, "slice-form");
}

const LOG: &str = "fn count(word: &str, most: usize) -> usize {
    word.len().min(most)
}

fn main() {
    let mut seen = HashMap::new();
    seen.insert(\"one\", count(\"one\", 9));
    
}
";

#[test]
#[ignore = "it needs a built host and rust-analyzer"]
fn a_language_server_helps_with_edits() {
    let project = Project::new();
    fs::write(project.0.path().join("src/main.rs"), LOG).unwrap();
    let mut session = project.open("src/main.rs");
    let choices = |screen: &Screen| -> Vec<String> {
        let rows = screen.documentation.iter().flat_map(|pane| &pane.rows);
        rows.map(Row::text).collect()
    };

    session.press("M-g g 6 : 2 1 RET");
    let ask = |session: &mut Session| session.press("ESC C-c a");
    let screen = session.ask("fixes", ask, |screen| {
        choices(screen).iter().any(|title| title == "Import `std::collections::HashMap`")
    });
    draw(&screen, "slice-fixes");
    session.write("import collections::hashmap");
    let screen = session.wait("preview", |screen| {
        let mut lines = screen.documentation.iter().flat_map(|pane| &pane.diff);
        lines
            .any(|line| line.kind == DiffKind::New && line.text == "use std::collections::HashMap;")
    });
    draw(&screen, "slice-preview");
    session.press("RET");
    session.wait("fix", |screen| has_line(screen, "use std::collections::HashMap;"));

    // The errors of cargo stay until the file is saved.
    session.press("C-x C-s");
    session.wait("no error", |screen| screen.mode.errors == 0 && screen.mode.signs == "U:---");

    session.press("M-> up up end RET");
    session.write("let all = count(\"two\",");
    let screen = session.wait("signature", |screen| {
        screen.bottom.get(screen.bottom_strong.clone()) == Some("most: usize")
    });
    assert_eq!(screen.bottom, "fn count(word: &str, most: usize) -> usize");
    draw(&screen, "slice-signature");
    session.write(" 2);");

    session.press("C-a M-f M-f M-f");
    let ask = |session: &mut Session| session.press("ESC M-?");
    let screen = session.ask("references", ask, |screen| choices(screen).len() == 3);
    draw(&screen, "slice-references");
    session.press("RET");
    // After the last reference comes the first one, which is the definition.
    assert_eq!(session.screen().mode.place.map(|(_, column)| column), Some(4));
    session.press("M-,");

    session.press("M-f C-=");
    let selected = |session: &Session| {
        let document = session.editor.document();
        document.text().slice(document.selections().primary().range())
    };
    session.wait("selection", |screen| screen.rows.iter().any(|row| !row.selected.is_empty()));
    assert_eq!(selected(&session), "two");
    for _ in 0..9 {
        if selected(&session).starts_with("count(") {
            break;
        }
        session.press("C-=");
    }
    assert_eq!(selected(&session), "count(\"two\", 2)");
    let screen = session.screen();
    draw(&screen, "slice-selection");

    session.press("M-> RET");
    session.write("fn or_zero(number: Option<u8>) -> u8 { match number {} }");
    session.press("C-b C-b C-b");
    let ask = |session: &mut Session| session.press("ESC C-c f");
    let screen = session.ask("only fix", ask, |screen| has_line(screen, "    None => todo!(),"));
    draw(&screen, "slice-only-fix");
}

const SHAPES: &str = "//! Shapes with an area.

pub struct Circle {
    pub radius: f64,
}

pub enum Unit {
    Meter,
    Foot,
}

impl Circle {
    pub const fn new(radius: f64) -> Self {
        Self { radius }
    }

    pub fn area(&self) -> f64 {
        self.radius * self.radius * 3.14
    }
}

pub fn total_area(circles: &[Circle]) -> f64 {
    circles.iter().map(Circle::area).sum()
}
";

#[test]
#[ignore = "it needs a built host and rust-analyzer"]
fn a_language_server_finds_symbols() {
    let project = Project::new();
    fs::write(project.0.path().join("src/main.rs"), "mod shapes;\n\nfn main() {}\n").unwrap();
    fs::write(project.0.path().join("src/shapes.rs"), SHAPES).unwrap();
    let mut session = project.open("src/main.rs");

    let ask = |session: &mut Session| session.press("ESC M-g i");
    let has_two =
        |screen: &Screen| screen.documentation.as_ref().is_some_and(|pane| pane.rows.len() == 2);
    session.ask("symbols", ask, has_two);
    session.press("ESC");

    let search = |session: &mut Session| {
        session.press("ESC C-x p s");
        session.write("area");
    };
    let screen = session
        .ask("search", search, |screen| screen.hint.as_ref().is_some_and(|hint| hint.count == 2));
    assert_eq!(screen.hint.unwrap().about, "function in Circle   src/shapes.rs:17");
    session.press("TAB");
    draw(&session.screen(), "slice-project-symbols");
    session.press("C-n RET");
    let screen = session.wait("jump", |screen| screen.mode.name == "shapes.rs");
    assert_eq!(screen.mode.place, Some((22, 8)));

    let has_all =
        |screen: &Screen| screen.documentation.as_ref().is_some_and(|pane| pane.rows.len() == 9);
    let screen = session.ask("symbols of the other file", ask, has_all);
    draw(&screen, "slice-symbols");
    session.write("new");
    session.press("RET");
    assert_eq!(session.screen().mode.place, Some((13, 18)));
    session.press("M-, M-,");
    assert_eq!(session.screen().mode.name, "main.rs");
}

#[test]
#[ignore = "it needs a built host"]
fn a_search_marks_its_matches_in_a_file() {
    let project = Project::new();
    fs::write(project.0.path().join("src/main.rs"), include_str!("alarm.rs")).unwrap();
    let mut session = project.start("src/main.rs");
    session.wait("colors", |screen| {
        screen.rows.iter().flat_map(|row| &row.parts).any(|part| part.kind == Some(Kind::Keyword))
    });
    session.press("C-s");
    session.write("alarm");
    session.press("C-s C-s");
    let screen = session.screen();
    assert!(screen.note.starts_with("3 of "), "{}", screen.note);
    draw_both(&screen, "search");
    session.press("C-g C-s M-r");
    session.write(r"\bfn \w+(");
    let screen = session.screen();
    assert_eq!(screen.note, "Unclosed group");
    draw_both(&screen, "search-regex-error");
    session.press("DEL");
    let screen = session.screen();
    assert!(screen.note.starts_with("1 of "), "{}", screen.note);
    draw_both(&screen, "search-regex");
}

/// The row of a listing with a name.
fn row_of(screen: &Screen, name: &str) -> Option<usize> {
    let has_name = |row: &Row| row.pieces.iter().any(|piece| piece.text == name);
    screen.rows.iter().position(has_name)
}

#[test]
#[ignore = "it needs a built host"]
fn a_folder_is_listed_and_changed() {
    let project = Project::new();
    let path = |name: &str| project.0.path().join(name);
    for folder in ["docs", "target/debug", "assets"] {
        fs::create_dir_all(path(folder)).unwrap();
    }
    fs::write(path(".gitignore"), "/target\n").unwrap();
    for number in [1, 2, 10] {
        fs::write(path(&format!("docs/chapter {number}.md")), "text\n".repeat(number * 99))
            .unwrap();
    }
    fs::write(path("target/debug/slice"), "").unwrap();
    fs::write(path("assets/logo.svg"), "x".repeat(18_432)).unwrap();
    fs::write(path("notes.txt"), "a note\n").unwrap();
    project.run("git add -A");
    project.run("git commit --quiet --message Files");
    fs::write(path("notes.txt"), "another note\n").unwrap();
    fs::write(path("docs/chapter 2.md"), "new\n").unwrap();
    fs::write(path("README.md"), "read\n").unwrap();

    let mut session = project.start("");
    let screen = session.wait("listing", |screen| {
        screen.is_listing && screen.mode.branch.is_some() && row_of(screen, "notes.txt").is_some()
    });
    draw_both(&screen, "dired");

    session.press("C-x C-f");
    session.write("d");
    session.press("TAB");
    let bottom = |screen: &Screen, end: &str| screen.bottom.ends_with(end);
    session.wait("folder name", |screen| bottom(screen, "/docs/"));
    session.write("c");
    session.press("TAB");
    session.wait("common start", |screen| bottom(screen, "/docs/chapter "));
    session.press("TAB C-n");
    let screen = session.screen();
    assert!(bottom(&screen, "/docs/chapter 1.md"));
    draw(&screen, "slice-path");
    session.press("C-g");

    let docs = row_of(&screen, "docs").unwrap();
    for _ in 1..docs {
        session.press("n");
    }
    session.press("i");
    let screen =
        session.wait("folder in place", |screen| row_of(screen, "chapter 10.md").is_some());
    draw_both(&screen, "dired-in-place");
    session.press("C-s");
    session.write("chapter");
    let screen = session.screen();
    assert_eq!(screen.note, "1 of 3");
    draw_both(&screen, "dired-search");
    session.press("C-g");
    session.press("(");
    draw_both(&session.screen(), "dired-long");

    session.press("(");
    go_to(&mut session, "chapter 10.md");
    session.press("C-o");
    let has_text =
        |screen: &Screen| screen.documentation.as_ref().is_some_and(|pane| pane.rows.len() > 1);
    draw_both(&session.wait("preview", has_text), "dired-preview");
    session.press("C-o");

    go_to(&mut session, "docs");
    session.press("m");
    go_to(&mut session, "notes.txt");
    session.press("m C");
    session.write("assets");
    session.press("RET");
    let screen = session.wait("plan of a copy", |screen| screen.bottom.contains("(y/n)"));
    draw_both(&screen, "dired-copy");
    session.press("y");
    session.wait("copy", |screen| screen.bottom == "Copied 2 files");
    assert_eq!(fs::read_to_string(path("assets/docs/chapter 2.md")).unwrap(), "new\n");

    go_to(&mut session, "notes.txt");
    session.press("D");
    let screen = session.wait("plan of a deletion", |screen| screen.bottom.contains("(y/n)"));
    draw_both(&screen, "dired-delete");
    session.press("y");
    session.wait("deletion", |screen| row_of(screen, "notes.txt").is_none());
    assert!(!path("notes.txt").exists());
    session.press("C-/");
    session.wait("undo", |screen| row_of(screen, "notes.txt").is_some());
    assert_eq!(fs::read_to_string(path("notes.txt")).unwrap(), "another note\n");

    go_to(&mut session, "README.md");
    session.press("C-x C-q");
    session.write("OLD-");
    draw_both(&session.screen(), "dired-names");
    session.press("C-c C-c");
    let screen = session.wait("plan of names", |screen| screen.bottom.starts_with("C-c C-c re"));
    draw_both(&screen, "dired-new-names");
    session.press("C-c C-c");
    let screen = session.wait("new names", |screen| {
        !screen.mode.language.starts_with("Editable") && row_of(screen, "OLD-README.md").is_some()
    });
    assert_eq!(screen.bottom, "Renamed README.md");
    assert!(path("OLD-README.md").exists() && !path("README.md").exists());
}

/// Puts the cursor of a listing on a file.
fn go_to(session: &mut Session, name: &str) {
    session.press("M-<");
    let row = row_of(&session.screen(), name).unwrap();
    for _ in 0..row {
        session.press("n");
    }
}

/// The program without its window.
#[cfg(unix)]
struct Running {
    app: App,
    messages: Receiver<Message>,
}

#[cfg(unix)]
impl Running {
    fn start(options: &Options, data: &Path) -> Self {
        let settings = Settings::new(&data.join("settings"));
        let (app, task) = App::new(options, &data.join("window"), &settings);
        let (sender, messages) = channel();
        let actions = into_stream(task).unwrap();
        thread::spawn(move || {
            for action in block_on_stream(actions) {
                if let Action::Output(message) = action
                    && sender.send(message).is_err()
                {
                    break;
                }
            }
        });
        Self { app, messages }
    }

    fn press(&mut self, keys: &str) {
        for key in keys.split(' ') {
            let _ = self.app.update(Message::Input(Input::Key(key.parse().unwrap())));
        }
    }

    fn wait(&mut self, message: &str) {
        while !self.app.editor.message().starts_with(message) {
            let next = self.messages.recv_timeout(LONG);
            let next = next.unwrap_or_else(|_| panic!("{:?}", self.app.editor.message()));
            let _ = self.app.update(next);
        }
    }
}

#[cfg(unix)]
#[test]
#[ignore = "it needs a built host"]
fn a_new_host_starts_after_the_old_one_ends() {
    let folder = tempfile::tempdir().unwrap();
    let path = |name: &str| folder.path().join(name);
    let file = path("a.txt");
    fs::write(&file, "one\n").unwrap();
    let script = format!(
        "#!/bin/sh\nexport TEXT_EDITOR_DATA='{}'\necho $$ > '{}'\nexec '{}'\n",
        path("host").display(),
        path("number").display(),
        host().display()
    );
    fs::write(path("start"), script).unwrap();
    fs::set_permissions(path("start"), fs::Permissions::from_mode(0o755)).unwrap();
    let options = Options {
        host: Some(path("start")),
        path: Some(file.to_str().unwrap().to_owned()),
        ..Options::default()
    };
    let mut running = Running::start(&options, folder.path());
    let kill = || {
        let number = fs::read_to_string(path("number")).unwrap();
        assert!(Command::new("kill").args(["-9", number.trim()]).status().unwrap().success());
    };
    while running.app.editor.name() != "a.txt" {
        let next = running.messages.recv_timeout(LONG).unwrap();
        let _ = running.app.update(next);
    }

    // A host that ran for a short time does not start again by itself.
    running.press("x");
    kill();
    running.wait("The host process exited. The next save starts a new one");
    running.press("y C-x C-s");
    running.wait("Saved ");
    assert_eq!(fs::read_to_string(&file).unwrap(), "xyone\n");

    running.app.started -= Duration::from_secs(60);
    running.press("z");
    kill();
    running.wait("The host process exited, and a new one starts");
    running.press("C-x C-s");
    running.wait("Saved ");
    assert_eq!(fs::read_to_string(&file).unwrap(), "xyzone\n");
}
