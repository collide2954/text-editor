//! The first slice of everything, against a real host in WSL.
//!
//! It needs a distribution with cargo, rust-analyzer and Git, and a host that was built there:
//! `TEXT_EDITOR_WSL=<distribution> TEXT_EDITOR_HOST=<file> cargo test -p text-editor -- --ignored`

use std::env;
use std::process::Command;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use iced::Size;
use text_editor_window::{Connection, Editor, Effect, Key, Kind, News, Screen};

use crate::options::Options;
use crate::page::{
    DARK,
    tests::{simulator, theme},
};

const PROJECT: &str = ".cache/text-editor/slice";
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
    news: Receiver<News>,
}

impl Session {
    fn perform(&self, effects: Vec<Effect>) {
        for effect in effects {
            if let Effect::Send(request) = effect {
                self.connection.send(request);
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
            let Ok(news) = self.news.recv_timeout(left) else { panic!("{what}: {screen:#?}") };
            match news {
                News::Reply(reply) => {
                    let effects = self.editor.receive(reply);
                    self.perform(effects);
                }
                News::Event(event) => self.editor.hear(event),
                News::Closed(reason) => panic!("{what}: {reason}"),
            }
        }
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
    let distribution = env::var("TEXT_EDITOR_WSL").unwrap();
    let host = env::var("TEXT_EDITOR_HOST").unwrap();
    shell(
        &distribution,
        &format!(
            "rm -rf {PROJECT} && cargo new --quiet --vcs git {PROJECT} && cd {PROJECT} \
             && printf '%s' '{TOOLCHAIN}' > rust-toolchain.toml && git config user.name Test && git config user.email test@example.com \
             && git config commit.gpgsign false && git add -A && git commit -qm Start"
        ),
    );
    let data = shell(&distribution, &format!("rm -rf {PROJECT}-data && echo ~/{PROJECT}-data"));
    let file = format!("{PROJECT}/src/main.rs");
    let options =
        Options { wsl: Some(distribution.clone()), host: Some(host.into()), ..Options::default() };
    let (sender, news) = channel();
    let connection = Connection::start(
        move || {
            let mut command = options.host_command()?;
            command.env("TEXT_EDITOR_DATA", data).env("WSLENV", "TEXT_EDITOR_DATA");
            Ok(command)
        },
        move |news| {
            let _ = sender.send(news);
        },
    );
    let mut session = Session { editor: Editor::default(), connection, news };
    session.editor.set_size(30, 96);

    let effects = session.editor.open(&file);
    session.perform(effects);
    session.wait("open", |screen| screen.name == "main.rs");
    session.wait("colors", |screen| {
        let mut parts = screen.rows[0].parts.iter();
        parts.any(|part| part.text == "fn" && part.kind == Some(Kind::Keyword))
    });
    session.wait("question", |screen| screen.bottom_cursor.is_some());
    session.press("y");

    session.press("C-e RET");
    session.write("    let a: u8 = \"one\";");
    session.press("C-x C-s");
    let screen = session.wait("error of rust-analyzer", |screen| screen.faults > 0);
    println!("  {}", screen.bottom);
    let mut window = simulator(&screen, DARK, Size::new(830.0, 648.0));
    let picture = window.snapshot(&theme(DARK)).unwrap();
    if let Ok(folder) = env::var("TEXT_EDITOR_PICTURES") {
        picture.matches_image(format!("{folder}/slice-error.png")).unwrap();
    }

    session.press("DEL DEL DEL DEL DEL DEL");
    session.write("1;");
    session.press("RET");
    session.write("    println!(\"{a}\");");
    session.press("C-x C-s");
    session.wait("save", |screen| screen.bottom.starts_with("Saved"));
    session.wait("no error", |screen| screen.faults == 0 && !screen.is_modified);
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
    let mut window = simulator(&screen, DARK, Size::new(830.0, 648.0));
    let picture = window.snapshot(&theme(DARK)).unwrap();
    if let Ok(folder) = env::var("TEXT_EDITOR_PICTURES") {
        picture.matches_image(format!("{folder}/slice-terminal.png")).unwrap();
    }

    let log = shell(
        &distribution,
        &format!("cd {PROJECT} && git log -1 --format=%s && git status --short"),
    );
    assert_eq!(log.lines().next(), Some("Print a number"));
    assert!(!log.contains("main.rs"), "{log}");
}
