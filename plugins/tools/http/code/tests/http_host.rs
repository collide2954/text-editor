//! Tests of the plugin as WebAssembly in a real host, with the keys of the editor and a server on this
//! computer.

#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

#[path = "../../../../../crates/text-editor-window/tests/session/mod.rs"]
mod session;

use std::fs;
use std::io::{Read, Write};
use std::mem::take;
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;
use std::time::Duration;

use serde_json::Value;
use tempfile::TempDir;
use text_editor_plugin::pack;
use text_editor_window::{Connection, Effect, News, PluginNews, Plugins, Screen, Settings};

use session::{Session, line};

/// Is long enough for a computer that does much else.
const PATIENCE: Duration = Duration::from_secs(120);
/// The rows and the cells of the window.
const SIZE: (usize, usize) = (40, 96);

/// The host and the component of the plugin of this build.
fn built() -> &'static [PathBuf; 2] {
    static BUILT: OnceLock<[PathBuf; 2]> = OnceLock::new();
    BUILT.get_or_init(|| {
        [
            build("--package text-editor-host --bin text-editor-host", "text-editor-host"),
            build("--package wasm-plugin-http --lib --target wasm32-wasip2", "wasm_plugin_http"),
        ]
    })
}

/// Builds a target, and returns its program or component.
fn build(arguments: &str, target: &str) -> PathBuf {
    let mut cargo = Command::new(env!("CARGO"));
    cargo.args(["build", "--locked", "--message-format", "json", "--package", "wasm-plugin-http"]);
    let output = cargo.args(arguments.split(' ')).stderr(Stdio::inherit()).output().unwrap();
    assert!(output.status.success());
    let messages = output.stdout.split(|byte| *byte == b'\n').filter(|line| !line.is_empty());
    let file = |message: Value| {
        let files = message["filenames"].as_array()?.iter().filter_map(Value::as_str);
        let component = files.map(Path::new).find(|file| file.extension() == Some("wasm".as_ref()));
        let file = message["executable"].as_str().map(Path::new).or(component)?;
        (message["target"]["name"] == target).then(|| file.to_owned())
    };
    messages.filter_map(|line| file(serde_json::from_slice(line).unwrap())).next_back().unwrap()
}

/// A server on this computer, which answers by the path of a request.
struct Server {
    port: u16,
    /// The requests, and an empty text for each connection that the plugin has closed early.
    requests: Receiver<String>,
}

impl Server {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (sender, requests) = channel();
        thread::spawn(move || {
            for stream in listener.incoming() {
                let sender = sender.clone();
                thread::spawn(move || answer(stream.unwrap(), &sender));
            }
        });
        Self { port, requests }
    }

    fn next(&self) -> String {
        self.requests.recv_timeout(PATIENCE).unwrap()
    }
}

/// Reads a request with a `Content-Length`, and sends the response for its path.
fn answer(mut stream: TcpStream, requests: &Sender<String>) {
    let mut request = Vec::new();
    let mut part = [0; 4096];
    let text = loop {
        let count = stream.read(&mut part).unwrap();
        request.extend_from_slice(&part[..count]);
        let text = String::from_utf8_lossy(&request).into_owned();
        if let Some((head, body)) = text.split_once("\r\n\r\n") {
            let length = head.lines().find_map(|line| line.strip_prefix("Content-Length: "));
            if body.len() >= length.map_or(0, |length| length.parse().unwrap()) {
                break text;
            }
        }
    };
    let path = text.split(' ').nth(1).unwrap().to_owned();
    let token = text.lines().find_map(|line| line.strip_prefix("Authorization: "));
    let token = token.unwrap_or_default().to_owned();
    let body = text.split_once("\r\n\r\n").unwrap().1.to_owned();
    let _ = requests.send(text);
    let send = |head: &str, body: &[u8]| {
        let mut stream = &stream;
        let head = format!("HTTP/1.1 {head}\r\nContent-Length: {}\r\n\r\n", body.len());
        stream.write_all(head.as_bytes()).and_then(|()| stream.write_all(body)).unwrap();
    };
    match &*path {
        "/echo" => send("201 Created\r\nContent-Type: application/json", body.as_bytes()),
        "/token" => send("200 OK\r\nX-Seen: yes", token.as_bytes()),
        "/large" => {
            send("200 OK\r\nContent-Type: text/plain", "a line\n".repeat(300_000).as_bytes());
        }
        "/binary" => send("200 OK\r\nContent-Type: image/png", b"\x89PNG\r\n\x1a\n\0\0\0"),
        "/moved" => send("302 Found\r\nLocation: http://example.com/", b""),
        "/early" => {
            let _ = (&stream).write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\nhalf");
            let _ = stream.shutdown(Shutdown::Both);
        }
        "/slow" => {
            // The connection ends when the user stops the request.
            let _ = stream.read(&mut part);
            let _ = requests.send(String::new());
        }
        _ => send("500 Internal Server Error", b"no such path"),
    }
}

enum Heard {
    Host(News),
    Plugins(PluginNews),
}

struct Window {
    session: Session,
    connection: Connection,
    plugins: Plugins,
    news: Receiver<Heard>,
    /// Whether the window and the host have the plugin.
    is_ready: bool,
    _data: TempDir,
}

impl Window {
    /// Opens a new file of a project with this text.
    fn new(project: &Path, text: &str) -> Self {
        let [program, component] = built();
        fs::create_dir(project.join(".git")).unwrap();
        let path = project.join("a.http");
        fs::write(&path, text).unwrap();
        let data = tempfile::tempdir().unwrap();
        let files = [
            ("plugin.toml", fs::read("../plugin.toml").unwrap()),
            ("http.wasm", fs::read(component).unwrap()),
        ];
        let package = data.path().join("http.tar.gz");
        fs::write(&package, pack(&files.map(|(name, file)| (name.into(), file)).into()).unwrap().1)
            .unwrap();
        let (sender, news) = channel();
        let own_sender = sender.clone();
        let settings = Settings::new(&data.path().join("settings"));
        let (plugins, active) =
            Plugins::start(data.path(), settings, Some(&package), move |news| {
                let _ = own_sender.send(Heard::Plugins(news));
            });
        let mut host = Command::new(program);
        host.env("TEXT_EDITOR_DATA", data.path().join("host"));
        // The test does not use the keyring of the user.
        host.env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent");
        let connection = Connection::start(
            || Ok(host),
            move |news| {
                let _ = sender.send(Heard::Host(news));
            },
        );
        let session = Session::new();
        let mut window = Self { session, connection, plugins, news, is_ready: false, _data: data };
        let effects = window.session.editor.set_plugins(active.plugins);
        window.take(effects);
        let effects = window.session.editor.set_size(SIZE.0, SIZE.1);
        window.take(effects);
        let effects = window.session.editor.open(path.to_str().unwrap());
        window.take(effects);
        let first = text.lines().next().unwrap().to_owned();
        window.wait(|screen| screen.rows.iter().any(|row| line(row) == first));
        while !window.is_ready {
            window.hear("no plugin");
        }
        window
    }

    fn take(&mut self, effects: Vec<Effect>) {
        self.session.take(effects);
        self.perform();
    }

    fn perform(&mut self) {
        for call in take(&mut self.session.calls) {
            self.connection.send(call);
        }
        for effect in take(&mut self.session.effects) {
            if let Effect::Plugins(job) = effect {
                self.plugins.send(job);
            }
        }
    }

    fn press(&mut self, keys: &str) {
        for key in keys.split(' ') {
            self.session.press(key);
            self.perform();
        }
    }

    /// Sends the request at the cursor for the first time, and answers yes to each question.
    fn send_first(&mut self) {
        self.press("C-c C-c");
        for question in [
            "Trust the project",
            "Allow the HTTP plugin from http.tar.gz to use network, local, keyring",
        ] {
            self.wait(|screen| screen.minibuffer().starts_with(question));
            self.press("C-c y");
        }
    }

    /// Handles the messages of the host until the screen is as expected.
    fn wait(&mut self, is_done: impl Fn(&Screen) -> bool) -> Screen {
        loop {
            let effects = self.session.editor.after_screen();
            self.take(effects);
            let screen = self.session.editor.screen(SIZE.0, SIZE.1);
            if is_done(&screen) {
                return screen;
            }
            self.hear(&format!("{} {:?} {:?}", screen.bottom, block(&screen), pane(&screen)));
        }
    }

    /// Handles the next message, or fails with the state of the screen.
    fn hear(&mut self, state: &str) {
        let heard =
            self.news.recv_timeout(PATIENCE).unwrap_or_else(|error| panic!("{error} {state}"));
        let editor = &mut self.session.editor;
        let effects = match heard {
            Heard::Host(News::Reply(reply)) => editor.receive(reply),
            Heard::Host(News::Event(event)) => editor.hear(event),
            Heard::Host(News::Closed(reason)) => panic!("{reason}"),
            Heard::Plugins(news) => {
                // The window has the commands of the plugin before it sends the package.
                self.is_ready |= matches!(news, PluginNews::Package(_));
                editor.hear_plugins(news)
            }
        };
        self.take(effects);
    }

    /// Waits for a block whose lines start with these texts.
    fn wait_for(&mut self, wanted: &[&str]) -> Screen {
        self.wait(|screen| {
            let lines = block(screen);
            lines.len() == wanted.len()
                && lines.iter().zip(wanted).all(|(line, start)| line.starts_with(start))
        })
    }
}

/// Returns the name of the pane and its visible lines.
fn pane(screen: &Screen) -> (&str, Vec<String>) {
    let pane = screen.documentation.as_ref();
    pane.map_or_default(|pane| (&*pane.mode.name, pane.rows.iter().map(line).collect()))
}

/// Returns the visible lines of the blocks.
fn block(screen: &Screen) -> Vec<String> {
    screen.rows.iter().filter(|row| row.is_block).map(line).collect()
}

/// Returns the labels of the visible buttons.
fn labels(screen: &Screen) -> Vec<&str> {
    let buttons = screen.rows.iter().filter_map(|row| row.button.as_ref());
    buttons.map(|button| button.label.as_str()).collect()
}

/// A project with a file of requests, and a window with it.
fn open(requests: &str) -> (Server, TempDir, Window) {
    let server = Server::start();
    let project = tempfile::tempdir().unwrap();
    let text = format!("@host = http://127.0.0.1:{}\n{requests}", server.port);
    let window = Window::new(project.path(), &text);
    (server, project, window)
}

#[test]
fn a_request_shows_its_response_and_a_file_can_be_its_body() {
    let requests = "POST {{host}}/echo\n\n< ./body.json\n";
    let (server, project, mut window) = open(requests);
    fs::write(project.path().join("body.json"), "{\"a\": [1, 2]}").unwrap();
    // The button is there before the plugin starts.
    let screen = window.wait(|_| true);
    assert_eq!(labels(&screen), ["Send"]);
    window.press("down");
    window.send_first();
    window.wait_for(&["201 Created  ", "{", "  \"a\": [", "    1,", "    2", "  ]", "}"]);
    assert!(server.next().ends_with("\r\n\r\n{\"a\": [1, 2]}"));
    // The response stays below its request after an edit.
    window.press("X");
    window.wait(|screen| screen.rows.iter().any(|row| line(row).starts_with("XPOST")));
    window.press("C-c C-f");
    window.wait_for(&["Folded, 7 lines"]);
}

#[test]
fn a_slow_request_stops() {
    let (server, _project, mut window) = open("GET {{host}}/slow\n");
    window.press("down");
    window.send_first();
    // Four gray bars stand for the response.
    window.wait(|screen| {
        let block = block(screen);
        labels(screen) == ["Stop"] && block.len() == 4 && block.iter().all(|line| line.trim() == "")
    });
    assert!(server.next().starts_with("GET /slow HTTP/1.1\r\n"));
    window.press("C-c C-i");
    window.wait_for(&["Stopped  "]);
    // The button arrives after the block.
    window.wait(|screen| labels(screen) == ["Send"]);
    assert_eq!(server.next(), "");
}

#[test]
fn a_large_response_is_cut_below_its_request_and_whole_in_the_pane() {
    let (_server, _project, mut window) = open("GET {{host}}/large\n");
    window.press("down");
    window.send_first();
    let screen = window.wait(|screen| block(screen).len() == 22);
    let lines = block(&screen);
    assert!(
        lines[0].starts_with("200 OK  ") && lines[0].ends_with("  2.0M bytes  text/plain"),
        "{lines:?}"
    );
    assert_eq!(lines[21], "299980 more lines, C-c C-o opens the whole response");
    window.press("C-c C-o");
    window
        .wait(|screen| pane(screen).0 == "*response*" && pane(screen).1[0].starts_with("GET http"));
    window.press("M->");
    let last = "Only the first 20000 lines of the body are here";
    window.wait(|screen| pane(screen).1.last().is_some_and(|line| line == last));
    window.press("q");
    window.wait(|screen| screen.documentation.is_none());
}

#[test]
fn a_response_that_is_not_text_and_a_broken_one_are_named() {
    let requests = "\
GET {{host}}/binary
###
GET {{host}}/early
###
GET {{host}}/moved
###
GET http://127.0.0.1:1/
";
    let (_server, _project, mut window) = open(requests);
    window.press("down");
    window.send_first();
    let mut wanted = vec!["200 OK  ", "The body is not text"];
    window.wait_for(&wanted);
    for next in [
        &["The connection ended before the end of the response  "][..],
        &["302 Found  ", "Location: http://example.com/"],
        &["The server refused the connection  "],
    ] {
        window.press("down down C-c C-c");
        wanted.extend(next);
        window.wait_for(&wanted);
    }
}

#[test]
fn a_hidden_value_never_appears_in_the_window() {
    let (server, _project, mut window) =
        open("GET {{host}}/token\nAuthorization: Bearer {{token}}\n");
    window.press("down");
    window.send_first();
    let label = format!("token for http://127.0.0.1:{}: ", server.port);
    window.wait(|screen| screen.bottom.starts_with(&label));
    window.session.write("abc123");
    let screen = window.wait(|_| true);
    assert_eq!(screen.bottom, format!("{label}******"));
    window.press("RET");
    // Linux has no keyring in this test.
    if cfg!(windows) {
        window.wait(|screen| screen.bottom.starts_with("Keep token for "));
        window.press("n");
    }
    window.wait_for(&["200 OK  ", "Bearer ***"]);
    assert!(server.next().contains("\r\nAuthorization: Bearer abc123\r\n"));
    window.press("C-c C-o");
    let screen =
        window.wait(|screen| pane(screen).1.last().is_some_and(|line| line == "Bearer ***"));
    assert!(!format!("{screen:?}").contains("abc123"));
    // The keys in the pane send the same request again, with the value in the memory.
    window.press("C-c C-c");
    assert!(server.next().contains("\r\nAuthorization: Bearer abc123\r\n"));
}
