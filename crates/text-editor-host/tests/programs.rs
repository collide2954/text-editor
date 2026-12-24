#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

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

#[test]
fn a_terminal_that_is_not_there_is_named() {
    let folder = tempfile::tempdir().unwrap();
    let mut session = Session::open(&folder.path().join("new.txt"));
    let call = Call::Type { terminal: TerminalId(9), bytes: Vec::new() };
    assert_eq!(session.ask(call), Err(Problem::UnknownTerminal));
}
