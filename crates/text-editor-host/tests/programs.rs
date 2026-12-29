#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod shared;

use std::fs;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
#[cfg(unix)]
use std::path::PathBuf;
use std::process::Command;
use std::sync::mpsc::{Receiver, channel};
use std::thread;
use std::time::{Duration, Instant};

use shared::{bring, environment, go, old_python, python as python_plugin, trust};
use text_editor_protocol::{
    Answer, Call, Event, FileId, Grid, Passage, Problem, Reply, Request, TerminalId,
};
#[cfg(unix)]
use text_editor_text::{Change, Edit};
use text_editor_window::{Connection, News};

/// Go builds its library for the first test, which can take minutes on Windows.
const LONG: Duration = Duration::from_secs(180);
const FILE: FileId = FileId(0);

struct Session {
    connection: Connection,
    news: Receiver<News>,
    next: u64,
    shown: Grid,
    _data: tempfile::TempDir,
}

impl Session {
    fn open(path: &Path) -> Self {
        Self::with(path, &[])
    }

    #[cfg(unix)]
    fn with_shell(path: &Path, shell: &Path) -> Self {
        Self::with(path, &[("SHELL", shell.to_str().unwrap())])
    }

    /// Opens a file in a host with these environment variables.
    fn with(path: &Path, variables: &[(&str, &str)]) -> Self {
        let (sender, news) = channel();
        let data = tempfile::tempdir().unwrap();
        let mut host = Command::new(env!("CARGO_BIN_EXE_text-editor-host"));
        host.envs(variables.iter().copied()).env("TEXT_EDITOR_DATA", data.path());
        let connection = Connection::start(
            || Ok(host),
            move |news| {
                let _ = sender.send(news);
            },
        );
        let shown = Grid::default();
        let mut session = Self { connection, news, next: 1, shown, _data: data };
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

    /// Waits until a program or only the shell runs in the terminal.
    fn wait_for_program(&mut self, terminal: TerminalId, name: Option<&str>) {
        let start = Instant::now();
        loop {
            let answer = self.ask(Call::Program { terminal });
            let Ok(Answer::Program(program)) = answer else { panic!("{answer:?}") };
            if program.as_deref().map(str::to_lowercase).as_deref() == name {
                return;
            }
            assert!(start.elapsed() < LONG, "{program:?}");
            thread::sleep(Duration::from_millis(50));
        }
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
    session.ask(trust(folder.path())).unwrap();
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
    let start = Call::StartTerminal { file: Some(FILE), folder: None, rows: 10, cells: 60 };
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
    let start = Call::StartTerminal { file: Some(FILE), folder: None, rows: 10, cells: 60 };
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
    let start = Call::StartTerminal { file: Some(FILE), folder: None, rows: 10, cells: 60 };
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
    let start = Call::StartTerminal { file: Some(FILE), folder: None, rows: 10, cells: 60 };
    let terminal = TerminalId(0);
    session.ask(start).unwrap();
    session.send(Call::Type { terminal, bytes: "yes flood\r".into() });
    session.wait_for("flood\nflood\nflood");
    for _ in 0..10 {
        session.next_news();
    }
}

#[test]
fn the_text_of_a_terminal_has_the_lines_above_the_screen() {
    let folder = tempfile::tempdir().unwrap();
    let mut session = Session::open(&folder.path().join("new.txt"));
    let terminal = TerminalId(0);
    session
        .ask(Call::StartTerminal { file: Some(FILE), folder: None, rows: 5, cells: 40 })
        .unwrap();
    for number in 10..30 {
        let line = format!("echo a$(({number}+0))b\r");
        session.send(Call::Type { terminal, bytes: line.into() });
    }
    let last = if cfg!(windows) { "a$((29+0))b" } else { "a29b" };
    session.wait_for(last);
    let Ok(Answer::Text(text)) = session.ask(Call::Scrollback { terminal }) else {
        panic!("there is no text")
    };
    assert!(text.lines().count() > 20, "{text}");
    assert!(cfg!(windows) || text.lines().any(|line| line == "a10b"), "{text}");
    assert!(text.contains(last) && text.lines().all(|line| line.trim_end_matches(' ') == line));
    let missing = session.ask(Call::Scrollback { terminal: TerminalId(9) });
    assert_eq!(missing, Err(Problem::UnknownTerminal));
}

/// Adds a program that prints `a42b`.
fn add_greeting(programs: &Path) {
    if cfg!(windows) {
        fs::write(programs.join("greet.cmd"), "@echo a42b").unwrap();
    } else {
        fs::write(programs.join("greet"), "echo a$((40+2))b\n").unwrap();
        #[cfg(unix)]
        fs::set_permissions(programs.join("greet"), PermissionsExt::from_mode(0o755)).unwrap();
    }
}

/// A project without a plugin and without Python.
#[test]
fn a_new_terminal_has_the_environment_of_a_trusted_project() {
    let folder = tempfile::tempdir().unwrap();
    let environment = folder.path().join(".pixi/envs/default");
    let programs = environment.join(if cfg!(windows) { "Scripts" } else { "bin" });
    fs::create_dir_all(&programs).unwrap();
    fs::create_dir(environment.join("conda-meta")).unwrap();
    fs::write(folder.path().join("pixi.toml"), "").unwrap();
    add_greeting(&programs);
    let mut session = Session::open(&folder.path().join("a.txt"));
    session.ask(trust(folder.path())).unwrap();
    session
        .ask(Call::StartTerminal { file: Some(FILE), folder: None, rows: 10, cells: 60 })
        .unwrap();
    session.send(Call::Type { terminal: TerminalId(0), bytes: "greet\r".into() });
    session.wait_for("a42b");
}

#[test]
fn a_new_terminal_has_the_programs_of_the_selected_environment() {
    let folder = tempfile::tempdir().unwrap();
    let programs = environment(&folder.path().join("own"));
    add_greeting(&programs);
    let mut session = Session::open(&folder.path().join("a.py"));
    for call in bring(&python_plugin()) {
        session.ask(call).unwrap();
    }
    session.ask(trust(folder.path())).unwrap();
    session.ask(Call::UseEnvironment { file: FILE, folder: Some("own".into()) }).unwrap();
    session
        .ask(Call::StartTerminal { file: Some(FILE), folder: None, rows: 10, cells: 60 })
        .unwrap();
    session.send(Call::Type { terminal: TerminalId(0), bytes: "greet\r".into() });
    session.wait_for("a42b");
}

/// A language server in place of `ty` and `ruff`. Its diagnostic contains its name, its argument and
/// its environment, and its formatter inserts its name.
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
        case $body in *'"untrustedWorkspace":true'*) name="$name with options" ;; esac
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
fn a_python_file_has_both_servers_after_the_yes_of_the_user() {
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
    session.send(trust(&folder));
    let mut told = Vec::new();
    while told.len() < 2 {
        if let News::Event(Event::Faults { index, faults, .. }) = session.next_news() {
            told.extend(faults.into_iter().map(|fault| (index, fault.message)));
        }
    }
    told.sort();
    let expected = [(0, "ty with options server .venv"), (1, "ruff server .venv")];
    assert_eq!(told, expected.map(|(index, text)| (index, text.to_owned())));
    let title = "ty with options".to_owned();
    let text = vec![Passage { text: title.clone(), ..Passage::default() }];
    let description = Answer::Description { title, text };
    assert_eq!(session.ask(Call::Describe { file: FILE, position: 0 }), Ok(description));
    let form = Change::new(vec![Edit::new(0..1, "ruff")]).unwrap();
    assert_eq!(session.ask(Call::Format { file: FILE, imports: true }), Ok(Answer::Change(form)));
}

/// Runs a cell and a line of a file in a new environment. Without Python on the computer, this does
/// nothing.
fn run_code(plugin: &[u8], variables: &[(&str, &str)]) {
    let python = if cfg!(windows) { "python" } else { "python3" };
    let folder = tempfile::tempdir().unwrap();
    let own = folder.path().join(".venv");
    let made = Command::new(python).args(["-m", "venv", "--without-pip"]).arg(&own).status();
    if !made.is_ok_and(|status| status.success()) {
        eprintln!("This test needs Python");
        return;
    }
    let path = folder.path().join("é.py");
    let cell = "# %%\nimport sys\ndef f(a):\n    b = a * 2\n\n    return b / (a - 1)\nfor a in 20, 21:\n    \
                print(f'é={f(a) * 0 + a * 2}')\n\nsys.prefix == sys.base_prefix\n";
    fs::write(&path, format!("{cell}# %%\nf(1)\n")).unwrap();
    let mut session = Session::with(&path, variables);
    for call in bring(plugin) {
        session.ask(call).unwrap();
    }
    let end = cell.chars().count();
    let mut code = |start, end| session.ask(Call::Code { file: FILE, start, end });
    assert!(matches!(code(9, 9), Err(Problem::NotAllowed { .. })));
    session.ask(Call::Allow { plugin: "python".into(), programs: vec!["python".into()] }).unwrap();
    let mut code = |start, end| session.ask(Call::Code { file: FILE, start, end });
    assert!(matches!(code(9, 9), Err(Problem::NotTrusted { .. })));
    session.ask(trust(folder.path())).unwrap();
    let terminal = TerminalId(0);
    session
        .ask(Call::StartTerminal { file: Some(FILE), folder: None, rows: 40, cells: 100 })
        .unwrap();
    for (start, end) in [(9, 9), (end + 5, end + 9)] {
        let answer = session.ask(Call::Code { file: FILE, start, end });
        let Ok(Answer::Code(code)) = answer else { panic!("{answer:?}") };
        session.send(Call::RunCode { terminal, code });
    }
    session.wait_for("é=42.0");
    session.wait_for("False");
    session.wait_for("\n6");
    session.wait_for("ZeroDivisionError");
}

#[test]
fn code_runs_in_the_environment_of_the_project() {
    run_code(&python_plugin(), &[]);
}

#[test]
fn code_runs_with_the_first_python_plugin() {
    run_code(&old_python(), &[]);
}

#[test]
fn code_runs_in_the_basic_prompt_of_python() {
    run_code(&python_plugin(), &[("PYTHON_BASIC_REPL", "1")]);
}

#[test]
fn a_program_in_the_terminal_is_named_and_ends_with_it() {
    let folder = tempfile::tempdir().unwrap();
    let mut session = Session::open(&folder.path().join("new.txt"));
    let start = Call::StartTerminal { file: Some(FILE), folder: None, rows: 10, cells: 60 };
    let terminal = TerminalId(0);
    session.ask(start).unwrap();
    session.send(Call::Type { terminal, bytes: "echo a$((40+2))b\r".into() });
    session.wait_for("a");
    session.wait_for_program(terminal, None);
    let (line, name) =
        if cfg!(windows) { ("ping -n 100 127.0.0.1\r", "ping") } else { ("sleep 100\r", "sleep") };
    session.send(Call::Type { terminal, bytes: line.into() });
    session.wait_for_program(terminal, Some(name));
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

/// Returns the call that runs a command in the first terminal.
fn run(folder: &Path, words: &[&str]) -> Call {
    let words = words.iter().map(|&word| word.to_owned()).collect();
    Call::Run { terminal: TerminalId(0), folder: folder.to_str().unwrap().into(), words }
}

#[test]
fn a_command_runs_in_its_folder() {
    let folder = tempfile::tempdir().unwrap();
    let (first, second) = (folder.path().join("a b"), folder.path().join("it's & c"));
    for (folder, text) in [(&first, "one\n"), (&second, "two\n")] {
        fs::create_dir(folder).unwrap();
        fs::write(folder.join("d e.txt"), text).unwrap();
    }
    let hash = |folder| git(folder, &["hash-object", "d e.txt"]);
    let mut session = Session::open(&first.join("d e.txt"));
    let open = Call::Open { path: second.join("d e.txt").to_str().unwrap().into() };
    session.ask(open).unwrap();
    let terminal = TerminalId(0);
    session.ask(Call::StartTerminal { file: None, folder: None, rows: 20, cells: 100 }).unwrap();
    let run = |folder: &Path| run(folder, &["git", "hash-object", "d e.txt"]);
    assert_eq!(session.ask(run(&first)), Ok(Answer::Done));
    session.wait_for(&hash(&first));
    session.wait_for_program(terminal, None);
    session.send(Call::Type { terminal, bytes: "not complete".into() });
    assert_eq!(session.ask(run(&second)), Ok(Answer::Done));
    session.wait_for(&hash(&second));
}

#[test]
fn a_terminal_starts_in_the_folder_of_a_view() {
    let folder = tempfile::tempdir().unwrap();
    let shown = folder.path().join("shown");
    fs::create_dir(&shown).unwrap();
    fs::write(shown.join("only-here.txt"), "").unwrap();
    let mut session = Session::open(&folder.path().join("a.txt"));
    let path = Some(shown.to_str().unwrap().into());
    session.ask(Call::StartTerminal { file: None, folder: path, rows: 20, cells: 100 }).unwrap();
    let list = if cfg!(windows) { "dir\r" } else { "ls\r" };
    session.send(Call::Type { terminal: TerminalId(0), bytes: list.into() });
    session.wait_for("only-here.txt");
}

#[test]
fn a_new_shell_shows_its_first_command_once() {
    let folder = tempfile::tempdir().unwrap();
    let session = Session::open(&folder.path().join("new.txt"));
    shows_its_first_command_once(folder.path(), session);
}

/// Writes a shell that needs some seconds before it reads keys, such as one that loads a version
/// manager.
#[cfg(unix)]
fn slow_shell(folder: &Path, seconds: u32) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let shell = folder.join("slow");
    let start = "exec bash --norc --noprofile -i";
    fs::write(&shell, format!("#!/bin/sh\nsleep {seconds}\n{start}\n")).unwrap();
    fs::set_permissions(&shell, fs::Permissions::from_mode(0o755)).unwrap();
    shell
}

/// `/bin/sh` never reads single keys.
#[test]
#[cfg(unix)]
fn a_slow_or_a_simple_shell_shows_its_first_command_once() {
    let folder = tempfile::tempdir().unwrap();
    for shell in [slow_shell(folder.path(), 3), "/bin/sh".into()] {
        let session = Session::with_shell(&folder.path().join("new.txt"), &shell);
        shows_its_first_command_once(folder.path(), session);
    }
}

fn shows_its_first_command_once(folder: &Path, mut session: Session) {
    session
        .ask(Call::StartTerminal { file: Some(FILE), folder: None, rows: 20, cells: 200 })
        .unwrap();
    assert_eq!(session.ask(run(folder, &["git", "--exec-path"])), Ok(Answer::Done));
    session.wait_for("git-core");
    assert_eq!(shown(&session.shown).matches("--exec-path").count(), 1);
}

/// Opens a new file, and starts a shell that needs a second before it reads keys.
#[cfg(unix)]
fn with_slow_shell(folder: &Path) -> Session {
    let mut session = Session::with_shell(&folder.join("new.txt"), &slow_shell(folder, 1));
    session
        .ask(Call::StartTerminal { file: Some(FILE), folder: None, rows: 20, cells: 200 })
        .unwrap();
    session
}

/// Such as the keys of a user who runs a test and then switches to the terminal.
#[cfg(unix)]
#[test]
fn keys_typed_while_a_new_shell_starts_do_not_change_its_first_command() {
    let folder = tempfile::tempdir().unwrap();
    let mut session = with_slow_shell(folder.path());
    let terminal = TerminalId(0);
    session.send(run(folder.path(), &["git", "--exec-path"]));
    session.send(Call::Type { terminal, bytes: "x".into() });
    // The shell shows the folder of Git, or that it has not found the command.
    while !["git-core", "found"].iter().any(|text| shown(&session.shown).contains(text)) {
        session.next_news();
    }
    assert!(!shown(&session.shown).contains("found"), "{}", shown(&session.shown));
}

#[cfg(unix)]
#[test]
fn a_new_shell_refuses_a_second_command_until_it_runs_the_first() {
    let folder = tempfile::tempdir().unwrap();
    let mut session = with_slow_shell(folder.path());
    let run = |words: &[&str]| run(folder.path(), words);
    session.send(run(&["git", "--exec-path"]));
    let starting = Problem::System("The terminal is still starting".into());
    assert_eq!(session.ask(run(&["cat"])), Err(starting));
    // `cat` would repeat the first command.
    session.wait_for("git-core");
    assert_eq!(shown(&session.shown).matches("--exec-path").count(), 1);
}

#[test]
fn a_command_waits_for_no_other_program() {
    let folder = tempfile::tempdir().unwrap();
    let mut session = Session::open(&folder.path().join("new.txt"));
    let terminal = TerminalId(0);
    session
        .ask(Call::StartTerminal { file: Some(FILE), folder: None, rows: 10, cells: 60 })
        .unwrap();
    let (line, name) =
        if cfg!(windows) { ("ping -n 100 127.0.0.1\r", "ping") } else { ("sleep 100\r", "sleep") };
    session.send(Call::Type { terminal, bytes: line.into() });
    session.wait_for_program(terminal, Some(name));
    let run = |words: &[&str]| run(folder.path(), words);
    let Err(Problem::System(text)) = session.ask(run(&["git"])) else { panic!("it runs") };
    assert_eq!(text.to_lowercase(), format!("{name} is running in the terminal"));
}

#[test]
fn a_named_file_is_found_from_the_folder_of_the_shell() {
    let folder = tempfile::tempdir().unwrap();
    let inner = folder.path().join("a/b");
    fs::create_dir_all(&inner).unwrap();
    for name in ["a/b/c.go", "a/d.go", "c.go"] {
        fs::write(folder.path().join(name), "").unwrap();
    }
    let mut session = Session::open(&inner.join("c.go"));
    let terminal = TerminalId(0);
    session
        .ask(Call::StartTerminal { file: Some(FILE), folder: None, rows: 10, cells: 60 })
        .unwrap();
    let path = |name: &str| {
        let path = dunce::canonicalize(folder.path().join(name)).unwrap();
        Ok(Answer::Path(path.to_str().unwrap().into()))
    };
    let whole = folder.path().join("a/d.go");
    for (name, expected) in [
        ("./c.go", path("a/b/c.go")),
        ("d.go", path("a/d.go")),
        ("a/d.go", path("a/d.go")),
        ("../../c.go", path("c.go")),
        (whole.to_str().unwrap(), path("a/d.go")),
        ("e.go", Err(Problem::System("No file e.go in the folder of the shell".into()))),
        ("b", Err(Problem::System("No file b in the folder of the shell".into()))),
    ] {
        let call = Call::Locate { terminal, path: name.into() };
        assert_eq!(session.ask(call), expected, "{name}");
    }
}

/// The runners of GitHub have Go. Other computers can lack it.
#[test]
fn go_runs_the_test_at_the_cursor_and_names_its_line() {
    if Command::new("go").arg("version").output().is_err() {
        assert!(std::env::var_os("CI").is_none(), "go is missing");
        return;
    }
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("a_test.go");
    let text = "package a\n\nimport \"testing\"\n\nfunc TestOther(t *testing.T) {}\n\n\
        func TestWrong(t *testing.T) {\n\tt.Error(\"wrong\")\n}\n";
    fs::write(folder.path().join("go.mod"), "module example.com/a\n\ngo 1.21\n").unwrap();
    fs::write(&path, text).unwrap();
    let mut session = Session::open(&path);
    for call in bring(&go()) {
        session.ask(call).unwrap();
    }
    session.ask(Call::Allow { plugin: "go".into(), programs: vec!["go".into()] }).unwrap();
    session.ask(trust(folder.path())).unwrap();
    let position = Some(text.find("t.Error").unwrap());
    let Ok(Answer::Command(words)) = session.ask(Call::Test { file: FILE, position }) else {
        panic!("there is no test")
    };
    let terminal = TerminalId(0);
    session
        .ask(Call::StartTerminal { file: Some(FILE), folder: None, rows: 30, cells: 120 })
        .unwrap();
    let own = folder.path().to_str().unwrap().to_owned();
    assert_eq!(session.ask(Call::Run { terminal, folder: own, words }), Ok(Answer::Done));
    session.wait_for("a_test.go:8:");
    assert!(!shown(&session.shown).contains("TestOther"));
    let place = session.ask(Call::Locate { terminal, path: "a_test.go".into() });
    let path = dunce::canonicalize(&path).unwrap();
    assert_eq!(place, Ok(Answer::Path(path.to_str().unwrap().into())));
}

#[test]
fn a_command_cannot_type_keys() {
    let folder = tempfile::tempdir().unwrap();
    let mut session = Session::open(&folder.path().join("new.txt"));
    session
        .ask(Call::StartTerminal { file: Some(FILE), folder: None, rows: 10, cells: 60 })
        .unwrap();
    let expected = Problem::System("Could not run the command: \"a\\rb\" cannot be quoted".into());
    assert_eq!(session.ask(run(folder.path(), &["git", "a\rb"])), Err(expected));
}

#[test]
fn a_terminal_that_is_not_there_is_named() {
    let folder = tempfile::tempdir().unwrap();
    let mut session = Session::open(&folder.path().join("new.txt"));
    let call = Call::Type { terminal: TerminalId(9), bytes: Vec::new() };
    assert_eq!(session.ask(call), Err(Problem::UnknownTerminal));
}
