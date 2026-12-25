//! A cell runs through the real host in a made-up kernel. This program plays the Python too, so
//! that the test needs none. That is why it has its own `main`.

#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

#[path = "../../text-editor-kernel/tests/made_up/mod.rs"]
mod made_up;

use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};
use std::{env, fs, thread};

use text_editor_plugin::{Package, pack_folder, sha256};
use text_editor_protocol::{
    Answer, Call, CellResult, Event, FileId, PluginVersion, Problem, Reply, Request, ResultKind,
};
use text_editor_text::{Change, Edit};
use text_editor_window::{Connection, News};

const LONG: Duration = Duration::from_secs(60);
const FILE: FileId = FileId(0);
const PYTHON: &str = if cfg!(windows) { "python" } else { "python3" };
/// The words that the made-up kernel knows are not Python.
const DOCUMENT: &str = "```{python}\nprint hello\nport\n```\n\n```{python}\nfail Oh\n```\n";

fn main() {
    if env::args().nth(1).is_some_and(|argument| argument == "-m") {
        return made_up::play();
    }
    a_cell_runs_in_a_kernel_that_ends_with_the_host();
    println!("a cell runs in a kernel that ends with the host ... ok");
}

struct Session {
    connection: Connection,
    news: Receiver<News>,
    next: u64,
    results: Vec<CellResult>,
}

impl Session {
    /// Starts a host that finds the made-up Python first.
    fn new(folder: &Path) -> Self {
        let programs = folder.join("programs");
        fs::create_dir(&programs).unwrap();
        let python = programs.join(format!("{PYTHON}{}", env::consts::EXE_SUFFIX));
        fs::copy(env::current_exe().unwrap(), python).unwrap();
        let others = env::var_os("PATH").unwrap();
        let path = env::join_paths([programs].into_iter().chain(env::split_paths(&others)));
        let mut host = Command::new(env!("CARGO_BIN_EXE_text-editor-host"));
        host.env("PATH", path.unwrap()).env("TEXT_EDITOR_DATA", folder.join("data"));
        let (sender, news) = channel();
        let tell = move |news| {
            let _ = sender.send(news);
        };
        let connection = Connection::start(|| Ok(host), tell);
        Self { connection, news, next: 1, results: Vec::new() }
    }

    fn send(&mut self, call: Call) -> u64 {
        self.next += 1;
        self.connection.send(Request { id: self.next, call });
        self.next
    }

    fn ask(&mut self, call: Call) -> Result<Answer, Problem> {
        let id = self.send(call);
        loop {
            match self.next_news() {
                News::Reply(Reply { id: answered, result }) if answered == id => return result,
                _ => {}
            }
        }
    }

    fn next_news(&mut self) -> News {
        let news = self.news.recv_timeout(LONG);
        let news = news.unwrap_or_else(|_| panic!("no news after {:?}", self.results));
        if let News::Event(Event::Results { results, .. }) = &news {
            self.results.clone_from(results);
        }
        news
    }

    fn wait(&mut self, is_done: impl Fn(&[CellResult]) -> bool) -> &[CellResult] {
        while !is_done(&self.results) {
            self.next_news();
        }
        &self.results
    }
}

fn studio() -> [Call; 2] {
    let bytes = pack_folder(Path::new("../../plugins/studio")).unwrap().1;
    let manifest = Package::read(&bytes).unwrap().manifest;
    let version = manifest.version.to_string();
    let active = vec![PluginVersion { id: manifest.id, version, sha256: sha256(&bytes) }];
    [Call::Plugins { active }, Call::Package { bytes }]
}

fn a_cell_runs_in_a_kernel_that_ends_with_the_host() {
    let folder = tempfile::tempdir().unwrap();
    let document: PathBuf = folder.path().join("a.qmd");
    fs::write(&document, DOCUMENT).unwrap();
    let mut session = Session::new(folder.path());
    let open = Call::Open { path: document.to_str().unwrap().into() };
    session.ask(open).unwrap();
    let run = |position| Call::RunCell { file: FILE, position };
    assert_eq!(session.ask(run(0)), Err(Problem::NoCells));
    for call in studio() {
        session.ask(call).unwrap();
    }

    let (plugin, name, program) = ("studio".to_owned(), "Studio".into(), PYTHON.to_owned());
    let refusal = Problem::NotAllowed { plugin: plugin.clone(), name, program: program.clone() };
    assert_eq!(session.ask(run(0)), Err(refusal));
    session.ask(Call::Allow { plugin, program }).unwrap();
    assert_eq!(session.ask(run(0)), Ok(Answer::Done));
    let is_over = |results: &[CellResult]| results.iter().all(|result| !result.runs);
    let results = session.wait(|results| !results.is_empty() && is_over(results));
    let [CellResult { position: 29, is_old: false, lines, .. }] = results else {
        panic!("{results:?}")
    };
    let [hello, port] = &lines[..] else { panic!("{lines:?}") };
    assert_eq!(hello.text, "hello");
    let port: u16 = port.text.parse().unwrap();
    assert!(TcpStream::connect(("127.0.0.1", port)).is_ok());

    let end = DOCUMENT.len() - 2;
    assert_eq!(session.ask(run(end)), Ok(Answer::Done));
    let results = session.wait(|results| results.len() == 2 && is_over(results));
    assert_eq!((&*results[1].lines[0].text, results[1].lines[0].kind), ("Oh", ResultKind::Error));
    let change = Change::new(vec![Edit::new(23..23, "!")]).unwrap();
    session.send(Call::Edit { file: FILE, change });
    let results = session.wait(|results| results[0].is_old);
    assert_eq!((results[0].position, results[1].is_old), (30, false));

    drop(session);
    let start = Instant::now();
    while TcpStream::connect(("127.0.0.1", port)).is_ok() {
        assert!(start.elapsed() < LONG, "the kernel still runs");
        thread::sleep(Duration::from_millis(50));
    }
}
