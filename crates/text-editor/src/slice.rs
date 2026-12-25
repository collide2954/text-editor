//! The program against a real host in WSL.
//!
//! It needs a distribution with cargo, rust-analyzer and Git, and a host that was built there:
//! `TEXT_EDITOR_WSL=<distribution> TEXT_EDITOR_HOST=<file> cargo test -p text-editor -- --ignored`

use std::env;
use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use iced::Size;
use tempfile::TempDir;
use text_editor_plugin::pack_folder;
use text_editor_window::{
    Connection, Editor, Effect, Key, Kind, News, PluginNews, Plugins, Screen,
};

use crate::options::Options;
use crate::page::{
    DARK,
    tests::{simulator, theme},
};

/// The project gets the tools of this repository, because the default ones can lack rust-analyzer.
const TOOLCHAIN: &str = include_str!("../../../rust-toolchain.toml");
const LONG: Duration = Duration::from_secs(60);

fn shell(distribution: &str, line: &str) -> String {
    let mut wsl = Command::new("wsl.exe");
    let output = wsl.args(["-d", distribution, "--cd", "~", "--exec", "bash", "-lc", line]);
    let output = output.output().unwrap();
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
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

/// A project with Git in WSL, in a folder of its own.
struct Project {
    distribution: String,
    folder: String,
}

impl Project {
    fn new(name: &str) -> Self {
        let distribution = env::var("TEXT_EDITOR_WSL").unwrap();
        let folder = format!(".cache/text-editor/{name}");
        shell(
            &distribution,
            &format!(
                "rm -rf {folder} && cargo new --quiet --vcs git {folder} && cd {folder} \
                 && printf '%s' '{TOOLCHAIN}' > rust-toolchain.toml && git config user.name Test && git config user.email test@example.com \
                 && git config commit.gpgsign false && git add -A && git commit -qm Start"
            ),
        );
        Self { distribution, folder }
    }

    fn shell(&self, line: &str) -> String {
        shell(&self.distribution, &format!("cd {} && {line}", self.folder))
    }

    fn open(&self, file: &str) -> Session {
        let host = env::var("TEXT_EDITOR_HOST").unwrap();
        let folder = &self.folder;
        let line = format!("rm -rf {folder}-data && echo ~/{folder}-data");
        let data = shell(&self.distribution, &line);
        let wsl = Some(self.distribution.clone());
        let local = tempfile::tempdir().unwrap();
        let package = local.path().join("rust.tar.gz");
        fs::write(&package, pack_folder(Path::new("../../plugins/rust")).unwrap().1).unwrap();
        let options = Options { wsl, host: Some(host.into()), ..Options::default() };
        let (sender, news) = channel();
        let own_sender = sender.clone();
        let (plugins, active) = Plugins::start(local.path(), Some(&package), move |news| {
            let _ = own_sender.send(Heard::Plugins(news));
        });
        let connection = Connection::start(
            move || {
                let mut command = options.host_command()?;
                command.env("TEXT_EDITOR_DATA", data).env("WSLENV", "TEXT_EDITOR_DATA");
                Ok(command)
            },
            move |news| {
                let _ = sender.send(Heard::Host(news));
            },
        );
        let editor = Editor::default();
        let mut session = Session { editor, connection, plugins, news, _data: local };
        let effects = session.editor.set_plugins(active);
        session.perform(effects);
        session.editor.set_size(30, 96);
        let effects = session.editor.open(&format!("{folder}/{file}"));
        session.perform(effects);
        session.wait("open", |screen| screen.mode.name == file.rsplit('/').next().unwrap());
        session.wait("question", |screen| screen.bottom.contains("wants to run"));
        session.press("C-c y");
        session
    }
}

/// Draws a screen into the folder for pictures, if there is one.
fn draw(screen: &Screen, name: &str) {
    let mut window = simulator(screen, DARK, Size::new(830.0, 648.0));
    let picture = window.snapshot(&theme(DARK)).unwrap();
    if let Ok(folder) = env::var("TEXT_EDITOR_PICTURES") {
        picture.matches_image(format!("{folder}/{name}.png")).unwrap();
    }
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
#[ignore = "it needs WSL"]
fn a_rust_file_in_wsl_goes_from_an_error_to_a_commit() {
    let project = Project::new("slice");
    let mut session = project.open("src/main.rs");
    session.wait("colors", |screen| {
        let mut parts = screen.rows[0].parts.iter();
        parts.any(|part| part.text == "fn" && part.kind == Some(Kind::Keyword))
    });

    session.press("C-e RET");
    session.write("    let a: u8 = \"one\";");
    session.press("C-x C-s");
    let screen = session.wait("error of rust-analyzer", |screen| screen.mode.errors > 0);
    println!("  {}", screen.bottom);
    draw(&screen, "slice-error");

    session.press("DEL DEL DEL DEL DEL DEL");
    session.write("1;");
    session.press("RET");
    session.write("    println!(\"{a}\");");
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

    let log = project.shell("git log -1 --format=%s && git status --short");
    assert_eq!(log.lines().next(), Some("Print a number"));
    assert!(!log.contains("main.rs"), "{log}");
}

const MAIN: &str = "mod numbers;\n\nfn main() {\n    println!(\"{}\", numbers::double(2));\n}\n";
const NUMBERS: &str =
    "/// Gives twice the number.\npub fn double(number: u8) -> u8 {\n    number * 2\n}\n";

fn has_line(screen: &Screen, line: &str) -> bool {
    screen.rows.iter().any(|row| row.text() == line)
}

#[test]
#[ignore = "it needs WSL"]
fn a_language_server_in_wsl_helps_with_names() {
    let project = Project::new("names");
    for (file, text) in [("main", MAIN), ("numbers", NUMBERS)] {
        project.shell(&format!("printf '%s' '{text}' > src/{file}.rs"));
    }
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
        let mut lines = screen.documentation.iter().flat_map(|pane| &pane.lines);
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
    assert_eq!(project.shell("grep -l 'twice(' src/*.rs || true"), "");
    session.press("C-x s");
    session.wait("save of all", |screen| screen.bottom == "Saved 2 files");
    assert_eq!(project.shell("grep -l 'twice(' src/*.rs"), "src/main.rs\nsrc/numbers.rs");

    session.press("up end RET");
    session.write("    let _map = HashM");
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
    session.wait("import", |screen| screen.rows[0].line > 1);
    session.editor.scroll(-9);
    assert!(has_line(&session.screen(), "use std::collections::HashMap;"));

    session.write("::<u8,u8>::new( );");
    session.press("C-x C-s");
    let screen = session.wait("usual form", |screen| screen.bottom.starts_with("Saved"));
    assert!(has_line(&screen, "    let _map = HashMap::<u8, u8>::new();"), "{screen:#?}");
    draw(&screen, "slice-form");
}
