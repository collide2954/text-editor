//! A test of the plugin as WebAssembly in a real host, with the keys of the editor. Only Spotify and the
//! browser are made up. This build of the plugin sends all requests to this computer.

#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

#[path = "shared/server.rs"]
mod server;
#[path = "../../../../../crates/text-editor-window/tests/session/mod.rs"]
mod session;

use std::fs;
use std::io::{Read as _, Write as _};
use std::mem::take;
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use serde_json::Value;
use tempfile::TempDir;
use text_editor_interface::http::Url;
use text_editor_plugin::pack;
use text_editor_window::{Connection, Effect, News, PluginNews, Plugins, Screen, Settings};

use server::{CLIENT, Server};
use session::{Session, line};

/// Is long enough for a computer that does much else.
const PATIENCE: Duration = Duration::from_secs(120);
/// The rows and the cells of the window.
const SIZE: (usize, usize) = (40, 96);

/// Builds a target of the workspace, and returns its file.
fn build(arguments: &str) -> PathBuf {
    let mut cargo = Command::new(env!("CARGO"));
    cargo.args(["build", "--locked", "--message-format", "json"]).args(arguments.split(' '));
    let output = cargo.stderr(Stdio::inherit()).output().unwrap();
    assert!(output.status.success());
    let messages = output.stdout.split(|byte| *byte == b'\n').filter(|line| !line.is_empty());
    let file = |message: Value| {
        let files = message["filenames"].as_array()?.iter().filter_map(Value::as_str);
        let component = files.map(Path::new).find(|file| file.extension() == Some("wasm".as_ref()));
        let program = message["executable"].as_str().map(Path::new);
        program.or(component).map(Path::to_owned)
    };
    messages.filter_map(|line| file(serde_json::from_slice(line).unwrap())).next_back().unwrap()
}

/// Serves the made-up Spotify at an address of this computer, and returns its port.
fn serve(server: &Arc<Mutex<Server>>) -> u16 {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    server.lock().unwrap().address = format!("http://127.0.0.1:{port}");
    let server = Arc::clone(server);
    thread::spawn(move || {
        for stream in listener.incoming() {
            let (mut stream, mut request) = (stream.unwrap(), Vec::new());
            let mut buffer = [0; 4096];
            loop {
                let length = stream.read(&mut buffer).unwrap();
                if length == 0 {
                    break;
                }
                request.extend_from_slice(&buffer[..length]);
                let answer = server.lock().unwrap().respond(&request);
                if let Some(answer) = answer {
                    stream.write_all(&answer).unwrap();
                    break;
                }
            }
        }
    });
    port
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
    /// The pages for the browser.
    pages: Vec<String>,
    data: TempDir,
}

impl Window {
    fn new(port: u16) -> Self {
        let data = tempfile::tempdir().unwrap();
        let wasm = "--package wasm-plugin-spotify --lib --target wasm32-wasip2 \
                    --features made-up-server";
        // The build of the tests has the same features, so this does not build everything again.
        let host = build("--workspace --bin text-editor-host");
        let files = [
            ("plugin.toml", fs::read("../plugin.toml").unwrap()),
            ("spotify.wasm", fs::read(build(wasm)).unwrap()),
        ];
        let package = data.path().join("spotify.tar.gz");
        fs::write(&package, pack(&files.map(|(name, file)| (name.into(), file)).into()).unwrap().1)
            .unwrap();
        let own = data.path().join("host/plugin-data/spotify");
        fs::create_dir_all(&own).unwrap();
        fs::write(own.join("port"), port.to_string()).unwrap();
        let (sender, news) = channel();
        let own_sender = sender.clone();
        let settings = Settings::new(&data.path().join("settings"));
        let (plugins, active) =
            Plugins::start(data.path(), settings, Some(&package), move |news| {
                let _ = own_sender.send(Heard::Plugins(news));
            });
        let mut host = Command::new(host);
        // This keeps the test away from the keyring of the user, although this build does not use one.
        host.env("TEXT_EDITOR_DATA", data.path().join("host"))
            .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent");
        let connection = Connection::start(
            || Ok(host),
            move |news| {
                let _ = sender.send(Heard::Host(news));
            },
        );
        let session = Session::new();
        let is_ready = false;
        let mut window =
            Self { session, connection, plugins, news, is_ready, pages: Vec::new(), data };
        let effects = window.session.editor.set_plugins(active.plugins);
        window.take(effects);
        let effects = window.session.editor.set_size(SIZE.0, SIZE.1);
        window.take(effects);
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
            match effect {
                Effect::Plugins(job) => self.plugins.send(job),
                Effect::Browse(page) => self.pages.push(page),
                _ => {}
            }
        }
    }

    fn press(&mut self, keys: &str) {
        for key in keys.split(' ') {
            self.session.press(key);
            self.perform();
        }
    }

    fn write(&mut self, text: &str) {
        self.session.write(text);
        self.perform();
    }

    fn command(&mut self, name: &str) {
        self.press("M-x");
        self.write(name);
        self.press("RET");
    }

    /// Handles the messages of the host until the screen is as expected.
    fn wait(&mut self, is_done: impl Fn(&Screen) -> bool) -> Vec<String> {
        loop {
            let effects = self.session.editor.after_screen();
            self.take(effects);
            let screen = self.session.editor.screen(SIZE.0, SIZE.1);
            let lines: Vec<_> = screen.rows.iter().map(line).collect();
            if is_done(&screen) {
                return lines;
            }
            self.hear(&format!("{} {lines:#?}", screen.bottom));
        }
    }

    fn wait_for(&mut self, text: &str) -> Vec<String> {
        self.wait(|screen| screen.rows.iter().any(|row| line(row).contains(text)))
    }

    fn wait_for_bottom(&mut self, text: &str) {
        self.wait(|screen| screen.minibuffer().starts_with(text));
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
}

/// Opens an address like a browser, and returns the answer.
fn browse(address: &str) -> String {
    let url = Url::parse(address).unwrap();
    let mut stream = TcpStream::connect(("127.0.0.1", url.port().unwrap())).unwrap();
    let (path, query) = (url.path(), url.query().unwrap());
    write!(stream, "GET {path}?{query} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n").unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).unwrap();
    answer
}

#[test]
fn the_plugin_signs_in_and_controls_the_player_in_a_real_host() {
    let server = Arc::new(Mutex::new(Server::new()));
    let mut window = Window::new(serve(&server));
    window.command("spotify");
    window.wait_for_bottom("Allow the Remote for Spotify plugin");
    window.press("C-c y");
    window.wait_for("http://127.0.0.1:43821/callback");
    window.press("i");
    window.wait_for_bottom("Client ID: ");
    window.write(CLIENT);
    window.press("RET");
    window.wait_for(CLIENT);
    window.press("s");
    window.wait_for("Waiting for the browser");
    while window.pages.is_empty() {
        window.hear("no page");
    }
    let back = server.lock().unwrap().agree(&window.pages[0]);
    let browser = thread::spawn(move || browse(&back));
    window.wait_for("Track 1");
    assert!(browser.join().unwrap().contains("You can close this page"));
    window.wait_for("Playing on Kitchen");
    window.press("SPC");
    window.wait_for("Paused on Kitchen");
    // The answer of the server has the same state.
    while server.lock().unwrap().is_playing {
        window.hear("still playing");
    }
    window.press("/");
    window.wait_for_bottom("Search Spotify: ");
    window.write("blue");
    // The editor waits for the results, and takes the first one.
    window.press("RET");
    window.wait_for_bottom("blue song, Ann on Spotify: ");
    window.press("C-g");
    // The commands without a view work from every place.
    window.command("spotify-next");
    window.wait_for_bottom("Paused Track 2, Ann on Spotify");
    window.command("spotify-sign-out");
    window.wait_for_bottom("Signed out.");
    let own = window.data.path().join("host/plugin-data/spotify");
    let files: Vec<_> = fs::read_dir(own).unwrap().map(|file| file.unwrap().file_name()).collect();
    assert_eq!(files.len(), 2, "{files:?}");
}
