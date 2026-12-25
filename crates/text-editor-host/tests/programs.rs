#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod shared;

use std::fs;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;
use std::sync::mpsc::{Receiver, channel};
use std::thread;
use std::time::{Duration, Instant};

use shared::{bring, environment, python as python_plugin};
use text_editor_protocol::{
    Answer, Call, Event, FileId, Grid, Problem, Reply, Request, TerminalId,
};
#[cfg(unix)]
use text_editor_text::{Change, Edit};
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
        Self::with(path, &[])
    }

    /// Opens a file with a host that has some variables.
    fn with(path: &Path, variables: &[(&str, &str)]) -> Self {
        let (sender, news) = channel();
        let mut host = Command::new(env!("CARGO_BIN_EXE_text-editor-host"));
        host.env("TEXT_EDITOR_DATA", path.with_file_name("data"));
        host.envs(variables.iter().copied());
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
fn a_new_terminal_has_the_programs_of_the_chosen_environment() {
    let folder = tempfile::tempdir().unwrap();
    let programs = environment(&folder.path().join("own"));
    if cfg!(windows) {
        fs::write(programs.join("greet.cmd"), "@echo a42b").unwrap();
    } else {
        fs::write(programs.join("greet"), "echo a$((40+2))b\n").unwrap();
        #[cfg(unix)]
        fs::set_permissions(programs.join("greet"), PermissionsExt::from_mode(0o755)).unwrap();
    }
    let mut session = Session::open(&folder.path().join("a.py"));
    for call in bring(&python_plugin()) {
        session.ask(call).unwrap();
    }
    session.ask(Call::UseEnvironment { file: FILE, folder: Some("own".into()) }).unwrap();
    session.ask(Call::StartTerminal { file: Some(FILE), rows: 10, cells: 60 }).unwrap();
    session.send(Call::Type { terminal: TerminalId(0), bytes: "greet\r".into() });
    session.wait_for("a42b");
}

/// A language server in the place of `ty` and `ruff`. It writes its name with its argument, its
/// environment and its options as an error, and its name into the file as the usual form.
#[cfg(unix)]
const SERVER: &str = r#"#!/bin/sh
say() { printf 'Content-Length: %d\r\n\r\n%s' "${#1}" "$1"; }
name=${0##*/}
range='"range":{"start":{"line":0,"character":0},"end":{"line":0,"character":1}}'
while read -r _ length; do
    read -r _
    body=$(dd bs=1 count="${length%?}" 2>/dev/null)
    id=${body#*:} id=${id%%,*} uri=${body#*'"uri":"'} uri=${uri%%\"*}
    case $body in
    *'"initialize"'*)
        case $body in *'"untrustedWorkspace":true'*) name="$name careful" ;; esac
        say '{"id":0,"result":{"capabilities":{}}}' ;;
    *'/hover"'*) say '{"id":'$id',"result":{"contents":"'"$name"'"}}' ;;
    *'/formatting"'*) say '{"id":'$id',"result":[{'$range',"newText":"'"$name"'"}]}' ;;
    *'/didOpen"'*)
        fault='{'$range',"message":"'"$name $* ${VIRTUAL_ENV##*/}"'"}'
        say '{"method":"textDocument/publishDiagnostics","params":{"uri":"'$uri'","diagnostics":['"$fault"']}}' ;;
    esac
done
"#;

#[cfg(unix)]
#[test]
fn a_python_file_has_both_servers_after_a_yes() {
    let folder = tempfile::tempdir().unwrap();
    let folder = dunce::canonicalize(folder.path()).unwrap();
    let programs = folder.join("programs");
    fs::create_dir_all(&programs).unwrap();
    for name in ["ty", "ruff"] {
        fs::write(programs.join(name), SERVER).unwrap();
        fs::set_permissions(programs.join(name), PermissionsExt::from_mode(0o755)).unwrap();
    }
    environment(&folder.join(".venv"));
    let path = folder.join("a.py");
    fs::write(&path, "a = 1\n").unwrap();
    let all = format!("{}:{}", programs.display(), std::env::var("PATH").unwrap());
    let mut session = Session::with(&path, &[("PATH", &all)]);
    let [plugins, package] = bring(&python_plugin());
    session.ask(plugins).unwrap();
    session.send(package);
    let programs = loop {
        match session.next_news() {
            News::Event(Event::Asks { programs, .. }) => break programs,
            News::Event(Event::Faults { faults, .. }) => assert_eq!(faults, []),
            _ => {}
        }
    };
    assert_eq!(programs, ["ty server", "ruff server"]);
    session.send(Call::Allow { plugin: "python".into(), programs });
    let mut told = Vec::new();
    while told.len() < 2 {
        if let News::Event(Event::Faults { server, faults, .. }) = session.next_news() {
            told.extend(faults.into_iter().map(|fault| (server, fault.message)));
        }
    }
    told.sort();
    let expected = [(0, "ty careful server .venv"), (1, "ruff server .venv")];
    assert_eq!(told, expected.map(|(server, text)| (server, text.to_owned())));
    let title = "ty careful".to_owned();
    let description = Answer::Description { text: title.clone(), title };
    assert_eq!(session.ask(Call::Describe { file: FILE, position: 0 }), Ok(description));
    let form = Change::new(vec![Edit::new(0..1, "ruff")]).unwrap();
    assert_eq!(session.ask(Call::Format { file: FILE }), Ok(Answer::Change(form)));
}

/// Runs a cell and a line of a file with a Python of its own. Nothing happens without a Python on the
/// computer.
fn run_code(variables: &[(&str, &str)]) {
    let python = if cfg!(windows) { "python" } else { "python3" };
    let folder = tempfile::tempdir().unwrap();
    let own = folder.path().join(".venv");
    let made = Command::new(python).args(["-m", "venv", "--without-pip"]).arg(&own).status();
    if !made.is_ok_and(|status| status.success()) {
        eprintln!("There is no Python for this test");
        return;
    }
    let path = folder.path().join("é.py");
    let cell = "# %%\nimport sys\ndef f(a):\n    b = a * 2\n\n    return b / (a - 1)\nfor a in 20, 21:\n    \
                print(f'é={f(a) * 0 + a * 2}')\n\nsys.prefix == sys.base_prefix\n";
    fs::write(&path, format!("{cell}# %%\nf(1)\n")).unwrap();
    let mut session = Session::with(&path, variables);
    for call in bring(&python_plugin()) {
        session.ask(call).unwrap();
    }
    session.ask(Call::StartTerminal { file: Some(FILE), rows: 40, cells: 100 }).unwrap();
    let run = |start, end| Call::Run { terminal: None, file: FILE, start, end };
    session.send(run(9, 9));
    let end = cell.chars().count();
    session.send(run(end + 5, end + 9));
    session.wait_for("é=42.0");
    session.wait_for("False");
    session.wait_for("\n6");
    session.wait_for("ZeroDivisionError");
}

#[test]
fn code_runs_in_the_python_of_the_project() {
    run_code(&[]);
}

#[test]
fn code_runs_in_an_older_prompt_of_python() {
    run_code(&[("PYTHON_BASIC_REPL", "1")]);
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
