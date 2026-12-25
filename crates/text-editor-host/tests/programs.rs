#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::mpsc::{Receiver, channel};
use std::thread;
use std::time::{Duration, Instant};

use text_editor_protocol::{
    Answer, Call, Event, FileId, Grid, Problem, Reply, Request, TerminalId,
};
use text_editor_window::{Connection, News};

const LONG: Duration = Duration::from_secs(20);
const FILE: FileId = FileId(0);

struct Session {
    connection: Connection,
    news: Receiver<News>,
    next: u64,
    shown: Grid,
}

impl Session {
    fn open(path: &Path) -> Self {
        let (sender, news) = channel();
        let host = Command::new(env!("CARGO_BIN_EXE_text-editor-host"));
        let connection = Connection::start(
            || Ok(host),
            move |news| {
                let _ = sender.send(news);
            },
        );
        let mut session = Self { connection, news, next: 1, shown: Grid::default() };
        session.ask(Call::Open { path: path.to_str().unwrap().into() }).unwrap();
        session
    }

    fn send(&mut self, call: Call) -> u64 {
        let id = self.next;
        self.next += 1;
        self.connection.send(Request { id, call });
        id
    }

    fn ask(&mut self, call: Call) -> Result<Answer, Problem> {
        let id = self.send(call);
        loop {
            if let News::Reply(Reply { id: answered, result }) = self.next_news()
                && answered == id
            {
                return result;
            }
        }
    }

    fn next_news(&mut self) -> News {
        let Ok(news) = self.news.recv_timeout(LONG) else {
            panic!("no news, and the terminal shows:\n{}", shown(&self.shown));
        };
        if let News::Event(Event::Terminal { grid, .. }) = &news {
            self.shown = grid.clone();
        }
        news
    }

    /// Waits for a picture of the terminal that shows a text.
    fn wait_for(&mut self, text: &str) -> &Grid {
        while !shown(&self.shown).contains(text) {
            self.next_news();
        }
        &self.shown
    }
}

fn shown(grid: &Grid) -> String {
    let runs = grid.rows.iter().flatten();
    runs.map(|run| run.text.as_str()).collect::<Vec<_>>().join("\n")
}

fn git(folder: &Path, arguments: &[&str]) -> String {
    let output = Command::new("git").arg("-C").arg(folder).args(arguments).output().unwrap();
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

#[test]
fn a_file_is_staged_and_committed() {
    let folder = tempfile::tempdir().unwrap();
    git(folder.path(), &["init", "--quiet"]);
    git(folder.path(), &["config", "user.name", "Test"]);
    git(folder.path(), &["config", "user.email", "test@example.com"]);
    git(folder.path(), &["config", "commit.gpgsign", "false"]);
    let path = folder.path().join("a.txt");
    fs::write(&path, "one\n").unwrap();
    fs::write(folder.path().join("b.txt"), "two\n").unwrap();
    let mut session = Session::open(&path);
    let commit = || Call::Commit { file: FILE, message: "Add \"one\"".into() };
    assert!(matches!(session.ask(commit()), Err(Problem::System(_))));
    assert_eq!(session.ask(Call::Stage { file: FILE }), Ok(Answer::Done));
    let Ok(Answer::Committed { summary }) = session.ask(commit()) else { panic!("no commit") };
    assert!(summary.ends_with(" Add \"one\""), "{summary}");
    assert_eq!(git(folder.path(), &["show", "--name-only", "--format="]), "a.txt");
}

#[test]
fn a_shell_runs_beside_the_file_and_ends() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("seen.txt");
    fs::write(&path, "").unwrap();
    let mut session = Session::open(&path);
    let start = Call::StartTerminal { file: Some(FILE), rows: 10, cells: 60 };
    let terminal = TerminalId(0);
    assert_eq!(session.ask(start), Ok(Answer::Terminal { terminal }));
    let mut type_in = |text: &str| {
        session.send(Call::Type { terminal, bytes: text.into() });
    };
    type_in("echo a$((40+2))b\r");
    type_in("ls\r");
    let command = if cfg!(windows) { "seen.txt" } else { "a42b" };
    if cfg!(windows) {
        type_in("dir\r");
    }
    assert_eq!(session.wait_for(command).rows.len(), 10);
    session.wait_for("seen.txt");
    session.send(Call::Resize { terminal, rows: 5, cells: 40 });
    session.send(Call::Type { terminal, bytes: "exit\r".into() });
    while session.next_news() != News::Event(Event::Ended { terminal }) {}
}

#[cfg(unix)]
#[test]
fn a_tab_in_a_terminal_is_a_gap() {
    let folder = tempfile::tempdir().unwrap();
    let mut session = Session::open(&folder.path().join("new.txt"));
    let start = Call::StartTerminal { file: Some(FILE), rows: 10, cells: 60 };
    let terminal = TerminalId(0);
    session.ask(start).unwrap();
    session.send(Call::Type { terminal, bytes: "printf 'a\\tb%s\\n' c\r".into() });
    let grid = session.wait_for("bc");
    let runs: Vec<_> = grid.rows.iter().flatten().collect();
    assert!(runs.iter().any(|run| run.cell == 8 && run.text.trim_end() == "bc"), "{runs:?}");
    assert!(!runs.iter().any(|run| run.text.contains('\t')), "{runs:?}");
}

/// A program can hold its picture back until it is whole, and end before that.
#[cfg(unix)]
#[test]
fn a_picture_that_is_never_whole_comes_anyway() {
    let folder = tempfile::tempdir().unwrap();
    let mut session = Session::open(&folder.path().join("new.txt"));
    let start = Call::StartTerminal { file: Some(FILE), rows: 10, cells: 60 };
    let terminal = TerminalId(0);
    session.ask(start).unwrap();
    session.send(Call::Type { terminal, bytes: "printf '\\033[?2026hs%s\\n' een\r".into() });
    session.wait_for("seen");
}

/// Such as from a loop or a long build.
#[cfg(unix)]
#[test]
fn a_flood_of_output_is_shown() {
    let folder = tempfile::tempdir().unwrap();
    let mut session = Session::open(&folder.path().join("new.txt"));
    let start = Call::StartTerminal { file: Some(FILE), rows: 10, cells: 60 };
    let terminal = TerminalId(0);
    session.ask(start).unwrap();
    session.send(Call::Type { terminal, bytes: "yes flood\r".into() });
    session.wait_for("flood\nflood\nflood");
    for _ in 0..10 {
        session.next_news();
    }
}

#[test]
fn a_program_in_the_terminal_is_named_and_ends_with_it() {
    let folder = tempfile::tempdir().unwrap();
    let mut session = Session::open(&folder.path().join("new.txt"));
    let start = Call::StartTerminal { file: Some(FILE), rows: 10, cells: 60 };
    let terminal = TerminalId(0);
    session.ask(start).unwrap();
    let wait_for = |session: &mut Session, name: Option<&str>| {
        let start = Instant::now();
        loop {
            let answer = session.ask(Call::Program { terminal });
            let Ok(Answer::Program(program)) = answer else { panic!("{answer:?}") };
            if program.as_deref().map(str::to_lowercase).as_deref() == name {
                return;
            }
            assert!(start.elapsed() < LONG, "{program:?}");
            thread::sleep(Duration::from_millis(50));
        }
    };
    session.send(Call::Type { terminal, bytes: "echo a$((40+2))b\r".into() });
    session.wait_for("a");
    wait_for(&mut session, None);
    let (line, name) =
        if cfg!(windows) { ("ping -n 100 127.0.0.1\r", "ping") } else { ("sleep 100\r", "sleep") };
    session.send(Call::Type { terminal, bytes: line.into() });
    wait_for(&mut session, Some(name));
    let end = session.send(Call::EndTerminal { terminal });
    let mut left = 2;
    while left > 0 {
        match session.next_news() {
            News::Event(Event::Ended { .. }) => left -= 1,
            News::Reply(Reply { id, result }) if id == end => {
                assert_eq!(result, Ok(Answer::Done));
                left -= 1;
            }
            _ => {}
        }
    }
    assert_eq!(session.ask(Call::Program { terminal }), Err(Problem::UnknownTerminal));
}

#[test]
fn a_terminal_that_is_not_there_is_named() {
    let folder = tempfile::tempdir().unwrap();
    let mut session = Session::open(&folder.path().join("new.txt"));
    let call = Call::Type { terminal: TerminalId(9), bytes: Vec::new() };
    assert_eq!(session.ask(call), Err(Problem::UnknownTerminal));
}
