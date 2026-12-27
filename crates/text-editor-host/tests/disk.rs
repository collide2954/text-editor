//! Open files that other programs change, with a real host.
#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod shared;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::{Duration, Instant};

use tempfile::TempDir;
use text_editor_protocol::{Answer, Call, Event, FileId, Problem, Reply, Request};
use text_editor_text::{Change, Edit};
use text_editor_window::{Connection, Editor, Effect, Key, News};

const HOST: &str = env!("CARGO_BIN_EXE_text-editor-host");
const LONG: Duration = Duration::from_secs(20);
/// Long enough for two checks of the watcher.
const QUIET: Duration = Duration::from_millis(1300);
const FILE: FileId = FileId(0);

struct Session {
    folder: TempDir,
    connection: Connection,
    news: Receiver<News>,
    next: u64,
    changes: Vec<(FileId, bool)>,
    has_windows_line_ends: bool,
}

/// Starts a host with this program and its arguments.
fn start(folder: &Path, program: &[&str]) -> (Connection, Receiver<News>) {
    let mut host = Command::new(program[0]);
    host.args(&program[1..]).env("TEXT_EDITOR_DATA", folder.join("data"));
    // A test can add a program to the folder.
    let paths = std::env::var_os("PATH").unwrap_or_default();
    let paths = std::env::split_paths(&paths);
    let paths = std::env::join_paths([folder.into()].into_iter().chain(paths)).unwrap();
    host.env("PATH", paths);
    let (sender, news) = channel();
    let connection = Connection::start(
        || Ok(host),
        move |news| {
            let _ = sender.send(news);
        },
    );
    (connection, news)
}

impl Session {
    /// Opens `a.txt` with this content.
    fn open(text: &str) -> Self {
        let folder = tempfile::tempdir().unwrap();
        fs::write(folder.path().join("a.txt"), text).unwrap();
        let (connection, news) = start(folder.path(), &[HOST]);
        let (changes, next, has_windows_line_ends) = (Vec::new(), 1, false);
        let mut session = Self { folder, connection, news, next, changes, has_windows_line_ends };
        session.ask(Call::Open { path: session.path("a.txt").to_str().unwrap().into() }).unwrap();
        session
    }

    fn path(&self, name: &str) -> PathBuf {
        self.folder.path().join(name)
    }

    fn write(&self, name: &str, text: &str) {
        fs::write(self.path(name), text).unwrap();
    }

    fn send(&mut self, call: Call) -> u64 {
        let id = self.next;
        self.next += 1;
        self.connection.send(Request { id, call });
        id
    }

    fn hear(&mut self, limit: Duration) -> Option<Reply> {
        match self.news.recv_timeout(limit) {
            Ok(News::Reply(reply)) => return Some(reply),
            Ok(News::Event(Event::DiskChanged { file, is_gone })) => {
                self.changes.push((file, is_gone));
            }
            Ok(News::Event(Event::Kept { has_windows_line_ends, .. })) => {
                self.has_windows_line_ends = has_windows_line_ends;
            }
            Ok(News::Event(_)) | Err(RecvTimeoutError::Timeout) => {}
            other => panic!("{other:?}"),
        }
        None
    }

    fn ask(&mut self, call: Call) -> Result<Answer, Problem> {
        let id = self.send(call);
        loop {
            match self.hear(LONG) {
                Some(reply) if reply.id == id => return reply.result,
                _ => {}
            }
        }
    }

    /// Waits for the next change on the disk.
    fn change(&mut self) -> (FileId, bool) {
        let start = Instant::now();
        while self.changes.is_empty() {
            assert!(start.elapsed() < LONG, "no change was reported");
            self.hear(QUIET);
        }
        self.changes.remove(0)
    }

    /// The changes in a time without any.
    fn rest(&mut self) -> Vec<(FileId, bool)> {
        let start = Instant::now();
        while start.elapsed() < QUIET {
            self.hear(QUIET.saturating_sub(start.elapsed()));
        }
        std::mem::take(&mut self.changes)
    }

    fn edit(&mut self, range: std::ops::Range<usize>, text: &str) {
        let change = Change::new(vec![Edit::new(range, text)]).unwrap();
        self.send(Call::Edit { file: FILE, change });
    }

    fn save(&mut self) -> Result<Answer, Problem> {
        self.ask(Call::Save { file: FILE, overwrite: false })
    }
}

fn text(text: &str) -> Answer {
    Answer::Text(text.into())
}

#[test]
fn each_change_of_another_program_is_told_once() {
    let mut session = Session::open("one");
    assert_eq!(session.rest(), []);
    session.write("a.txt", "two!");
    assert_eq!(session.change(), (FILE, false));
    assert_eq!(session.rest(), []);
    session.write("a.txt", "three");
    assert_eq!(session.change(), (FILE, false));
    assert_eq!(session.ask(Call::Reload { file: FILE }), Ok(text("three")));
    session.edit(0..3, "three");
    assert_eq!(session.rest(), []);
    assert_eq!(session.save(), Ok(Answer::Done));
}

#[test]
fn the_same_content_with_a_new_time_is_no_change() {
    let mut session = Session::open("one");
    session.write("a.txt", "one");
    let new = session.path("new");
    fs::write(&new, "one").unwrap();
    fs::rename(new, session.path("a.txt")).unwrap();
    assert_eq!(session.rest(), []);
}

#[test]
fn the_own_saves_are_no_changes() {
    let mut session = Session::open("one");
    let start = Instant::now();
    while start.elapsed() < QUIET {
        session.edit(0..0, "x");
        session.save().unwrap();
    }
    assert_eq!(session.rest(), []);
}

#[test]
fn a_deleted_file_is_told_and_can_come_back() {
    let mut session = Session::open("one");
    fs::remove_file(session.path("a.txt")).unwrap();
    assert_eq!(session.change(), (FILE, true));
    assert_eq!(session.rest(), []);
    session.write("a.txt", "one");
    assert_eq!(session.rest(), []);
    session.write("a.txt", "other");
    assert_eq!(session.change(), (FILE, false));
}

#[test]
fn new_line_ends_are_a_change_with_the_same_text() {
    let mut session = Session::open("a\nb\n");
    session.write("a.txt", "a\r\nb\r\n");
    assert_eq!(session.change(), (FILE, false));
    assert!(!session.has_windows_line_ends);
    assert_eq!(session.ask(Call::Reload { file: FILE }), Ok(text("a\nb\n")));
    assert_eq!(session.rest(), []);
    assert!(session.has_windows_line_ends);
    session.save().unwrap();
    assert_eq!(fs::read(session.path("a.txt")).unwrap(), b"a\r\nb\r\n");
}

#[test]
fn a_file_that_became_no_text_is_told_and_does_not_load() {
    let mut session = Session::open("one");
    fs::write(session.path("a.txt"), [0xff, 0xfe]).unwrap();
    assert_eq!(session.change(), (FILE, false));
    assert_eq!(session.ask(Call::Reload { file: FILE }), Err(Problem::NotText));
    assert_eq!(session.save(), Err(Problem::ChangedOnDisk));
}

#[test]
fn a_look_checks_the_files_and_a_closed_file_is_not_watched() {
    let mut session = Session::open("one");
    let b = session.path("b.txt");
    session.ask(Call::Open { path: b.to_str().unwrap().into() }).unwrap();
    session.ask(Call::Close { file: FILE }).unwrap();
    session.write("a.txt", "two");
    session.write("b.txt", "two");
    session.send(Call::Look);
    assert_eq!(session.change(), (FileId(1), false));
    assert_eq!(session.rest(), []);
}

#[test]
fn a_file_with_a_new_name_is_watched_there() {
    let mut session = Session::open("one");
    let b = session.path("b.txt");
    let call = Call::SaveAs {
        file: Some(FILE),
        path: b.to_str().unwrap().into(),
        text: "one!".into(),
        overwrite: false,
    };
    assert!(matches!(session.ask(call), Ok(Answer::Opened { file: FileId(1), .. })));
    assert_eq!(session.rest(), []);
    session.write("b.txt", "two");
    assert_eq!(session.change(), (FileId(1), false));
}

/// Without the lock on the state of the file, the host could wait for the thread forever.
#[test]
fn the_host_ends_while_it_watches_files() {
    let session = Session::open("one");
    let Session { connection, news, folder: _folder, .. } = session;
    drop(connection);
    let is_end = |news: &News| matches!(news, News::Closed(_));
    let start = Instant::now();
    while !is_end(&news.recv_timeout(LONG).unwrap()) {}
    assert!(start.elapsed() < LONG);
}

/// A window that is connected to the host of a session.
struct Window {
    session: Session,
    editor: Editor,
}

impl Window {
    fn open(text: &str) -> Self {
        let session = Session::open(text);
        let mut editor = Editor::default();
        editor.set_formats(false);
        let mut window = Self { session, editor };
        let path = window.session.path("a.txt");
        let effects = window.editor.open(path.to_str().unwrap());
        window.send(effects);
        window.wait(|editor| editor.name() == "a.txt");
        window
    }

    fn send(&self, effects: Vec<Effect>) {
        for effect in effects {
            if let Effect::Send(request) = effect {
                self.session.connection.send(request);
            }
        }
    }

    fn press(&mut self, keys: &str) {
        for key in keys.split(' ') {
            let effects = self.editor.press(key.parse().unwrap());
            self.send(effects);
        }
    }

    fn write(&mut self, text: &str) {
        for character in text.chars() {
            let effects = self.editor.press(Key::character(character));
            self.send(effects);
        }
    }

    fn wait(&mut self, is_done: impl Fn(&Editor) -> bool) {
        let start = Instant::now();
        while !is_done(&self.editor) {
            assert!(start.elapsed() < LONG, "{}: {}", self.text(), self.editor.message());
            let effects = match self.session.news.recv_timeout(LONG).unwrap() {
                News::Reply(reply) => self.editor.receive(reply),
                News::Event(event) => self.editor.hear(event),
                News::Closed(reason) => panic!("{reason}"),
            };
            self.send(effects);
        }
    }

    fn text(&self) -> String {
        self.editor.document().text().to_string()
    }

    fn on_disk(&self, name: &str) -> String {
        fs::read_to_string(self.session.path(name)).unwrap()
    }
}

#[test]
fn a_window_follows_the_disk_and_saves_afterwards() {
    let mut window = Window::open("one\ntwo\n");
    window.session.write("a.txt", "zero\none\ntwo\n");
    window.wait(|editor| editor.message() == "Reloaded a.txt");
    assert_eq!(window.text(), "zero\none\ntwo\n");
    window.press("x C-x C-s");
    window.wait(|editor| !editor.is_modified());
    assert_eq!(window.on_disk("a.txt"), "zero\nxone\ntwo\n");
    window.write("mine");
    window.session.write("a.txt", "theirs");
    window.wait(|editor| editor.message().starts_with("a.txt changed on disk"));
    window.press("C-x C-s n");
    assert_eq!(window.on_disk("a.txt"), "theirs");
    window.press("C-x C-s");
    window.wait(|editor| editor.message().contains("Save it again"));
    window.press("C-x C-s y");
    window.wait(|editor| !editor.is_modified());
    assert_eq!(window.on_disk("a.txt"), "zero\nxmineone\ntwo\n");
}

#[cfg(unix)]
#[test]
fn a_window_starts_a_new_host_and_saves_there() {
    let mut window = Window::open("one\ntwo\n");
    let number = window.session.path("number");
    let script = format!("echo $$ > '{}'; exec '{HOST}'", number.display());
    let program = ["sh", "-c", script.as_str()];
    let folder = window.session.folder.path().to_owned();
    // The first host has an end of its input, and the second one is killed.
    for text in ["x", "y"] {
        window.write(text);
        let ended = std::mem::replace(
            &mut window.session.connection,
            Connection::start(|| Ok(Command::new("true")), |_| {}),
        );
        if text == "y" {
            let number = fs::read_to_string(&number).unwrap();
            Command::new("kill").args(["-9", number.trim()]).status().unwrap();
        } else {
            drop(ended);
        }
        let reason = loop {
            if let News::Closed(reason) = window.session.news.recv_timeout(LONG).unwrap() {
                break reason;
            }
        };
        assert_eq!(window.editor.disconnect(&reason, Duration::ZERO), []);
        window.write("z");
        let effects = window.editor.press("C-x".parse().unwrap());
        window.send(effects);
        let effects = window.editor.press("C-s".parse().unwrap());
        assert_eq!(effects[0], Effect::StartHost);
        (window.session.connection, window.session.news) = start(&folder, &program);
        window.send(effects);
        window.wait(|editor| editor.message().starts_with("Saved"));
        assert_eq!(window.on_disk("a.txt"), window.text());
    }
    assert_eq!(window.on_disk("a.txt"), "xzyzone\ntwo\n");
    // The watcher of the new host follows the file.
    window.session.write("a.txt", "new");
    window.wait(|editor| editor.message() == "Reloaded a.txt");
}

#[test]
fn a_window_saves_under_another_name() {
    let mut window = Window::open("one");
    window.press("x C-x C-w");
    window.write("new/b.txt");
    window.press("RET");
    window.wait(|editor| editor.name() == "b.txt");
    assert_eq!(
        (window.on_disk("a.txt"), window.on_disk("new/b.txt")),
        ("one".into(), "xone".into())
    );
    window.press("y C-x C-s");
    window.wait(|editor| !editor.is_modified());
    assert_eq!(window.on_disk("new/b.txt"), "xyone");
}

#[test]
fn a_window_says_that_a_file_is_new() {
    let mut window = Window::open("one");
    let folder = window.session.path("new");
    window.press("C-x C-f");
    window.write("new/b.txt");
    window.press("RET");
    window.wait(|editor| editor.name() == "b.txt" && !editor.message().is_empty());
    let folder = dunce::canonicalize(folder.parent().unwrap()).unwrap().join("new");
    let message = format!("New file. A save creates the folder {}", folder.display());
    assert_eq!(window.editor.message(), message);
    window.press("x C-x C-s");
    window.wait(|editor| !editor.is_modified());
    assert_eq!(window.on_disk("new/b.txt"), "x");
    // The input starts in the folder of the new file.
    window.press("C-x C-f c . t x t RET");
    window.wait(|editor| editor.name() == "c.txt" && !editor.message().is_empty());
    assert_eq!(window.editor.message(), "New file");
    window.press("C-x C-f . . / a . t x t RET");
    window.wait(|editor| editor.name() == "a.txt");
    assert_eq!(window.editor.message(), "");
}

/// The host refuses an edit that the window did not send, which has the same effect as a mistake in
/// the position of a real one.
#[test]
fn a_refused_edit_does_not_change_what_is_saved() {
    let mut window = Window::open("one");
    let id = 1_000_000;
    let change = Change::new(vec![Edit::new(50..60, "")]).unwrap();
    let call = Call::Edit { file: FileId(1), change };
    window.session.connection.send(Request { id, call });
    window.press("a b C-x C-s");
    window.wait(|editor| !editor.is_modified());
    assert_eq!(window.on_disk("a.txt"), "abone");
    window.press("c C-x C-s");
    window.wait(|editor| !editor.is_modified());
    assert_eq!(window.on_disk("a.txt"), "abcone");
}

#[test]
fn a_scratch_text_is_saved_beside_the_other_files_of_the_host() {
    let mut window = Window::open("one");
    window.press("C-x k h i C-x C-s");
    window.wait(|editor| editor.prompt().is_some_and(|prompt| !prompt.input.is_empty()));
    let here = dunce::canonicalize(".").unwrap();
    let input = format!("{}{}", here.display(), std::path::MAIN_SEPARATOR);
    assert_eq!(window.editor.prompt().unwrap().input, input);
    let path = window.session.path("b.txt");
    window.write(path.to_str().unwrap());
    window.press("RET");
    window.wait(|editor| editor.name() == "b.txt");
    assert_eq!(window.on_disk("b.txt"), "hi");
}

/// A language server that writes everything that it receives to the file `log` beside it.
#[cfg(unix)]
#[test]
fn a_language_server_hears_of_a_loaded_version_and_of_a_replaced_text() {
    use std::os::unix::fs::PermissionsExt;

    let mut session = Session::open("");
    let (name, program) = ("text-editor-test-server", session.path("text-editor-test-server"));
    let answer = r#"{"jsonrpc":"2.0","id":0,"result":{"capabilities":{}}}"#;
    let log = session.path("log");
    // The host stops a server that closes its stdout, so `cat` keeps a copy of it.
    let script = format!(
        "#!/bin/sh\nprintf 'Content-Length: {}\\r\\n\\r\\n%s' '{answer}'\nexec cat 3>&1 > '{}'\n",
        answer.len(),
        log.display()
    );
    fs::write(&program, script).unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    for call in shared::bring(&shared::variant("1.0.0", name, "")) {
        session.ask(call).unwrap();
    }
    session.ask(Call::Allow { plugin: "rust".into(), programs: vec![name.into()] }).unwrap();
    session.ask(shared::trust(&session.path(""))).unwrap();
    session.write("a.rs", "one");
    let path = session.path("a.rs").to_str().unwrap().to_owned();
    session.ask(Call::Open { path }).unwrap();
    let file = FileId(1);

    let wait_for = |part: &str| {
        let start = Instant::now();
        while !fs::read_to_string(&log).is_ok_and(|text| text.contains(part)) {
            assert!(start.elapsed() < LONG, "{part}: {:?}", fs::read_to_string(&log));
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    wait_for("textDocument/didOpen");
    session.write("a.rs", "one two");
    assert_eq!(session.change(), (file, false));
    assert_eq!(session.ask(Call::Reload { file }), Ok(text("one two")));
    let change = Change::new(vec![Edit::new(3..3, " two")]).unwrap();
    session.send(Call::Edit { file, change });
    wait_for("textDocument/didSave");
    let log_now = fs::read_to_string(&log).unwrap();
    assert!(log_now.find("textDocument/didChange") < log_now.find("textDocument/didSave"));

    let change = Change::new(vec![Edit::new(50..60, "")]).unwrap();
    session.send(Call::Edit { file, change });
    session.send(Call::Replace { file, text: "whole".into(), edits: 2 });
    wait_for(r#""contentChanges":[{"text":"whole"}]"#);
}
