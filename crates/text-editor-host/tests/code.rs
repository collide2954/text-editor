//! Tests of plugins with code. They use real processes and a small plugin in WebAssembly.
#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

#[path = "code/folders.rs"]
mod folders;
#[path = "code/incoming.rs"]
mod incoming;
#[path = "code/network.rs"]
mod network;
#[path = "code/projects.rs"]
mod projects;
mod shared;

use std::fs::{self, File};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant, SystemTime};

use text_editor_interface::{Binding, FromPlugin, Pending, ToPlugin, decode, encode};
use text_editor_plugin::{GUIDE, Manifest, pack, plugin_folders};
use text_editor_protocol::{Answer, Call, Event, Problem, Reply, Request};
use text_editor_text::{Change, Edit};
use text_editor_window::{Connection, News};

use shared::{build, fixture as package, root};

const PLUGIN: &str = "fixture";
const LONG: Duration = Duration::from_secs(60);

struct Window {
    connection: Connection,
    news: Receiver<News>,
}

impl Window {
    /// Opens a window with a plugin.
    fn open(data: &Path, package: &[u8]) -> Self {
        Self::with(data, shared::bring(package), &[])
    }

    fn with(data: &Path, plugin: [Call; 2], variables: &[(&str, &Path)]) -> Self {
        let (sender, news) = channel();
        let mut host = Command::new(shared::HOST);
        host.env("TEXT_EDITOR_DATA", data).envs(variables.iter().copied());
        let connection = Connection::start(|| Ok(host), move |news| drop(sender.send(news)));
        let window = Self { connection, news };
        for call in plugin {
            window.call(call);
        }
        window
    }

    fn call(&self, call: Call) {
        self.connection.send(Request { id: 7, call });
    }

    fn start(&self) {
        self.call(Call::StartPlugin { plugin: PLUGIN.into(), zone: "UTC".into(), width: 80 });
    }

    /// Returns the next event about the plugin or the next problem.
    fn next(&self) -> Result<Event, Problem> {
        loop {
            match self.news.recv_timeout(LONG).unwrap() {
                News::Event(
                    event @ (Event::PluginWaits { .. }
                    | Event::FromPlugin { .. }
                    | Event::PluginEnded { .. }),
                ) => return Ok(event),
                News::Reply(Reply { id: 7, result: Err(problem) }) => return Err(problem),
                News::Closed(reason) => panic!("{reason}"),
                _ => {}
            }
        }
    }

    fn message(&self) -> FromPlugin {
        match self.next() {
            Ok(Event::FromPlugin { plugin, message }) if plugin == PLUGIN => {
                decode(&message).unwrap()
            }
            other => panic!("{other:?}"),
        }
    }

    fn say(&self) -> String {
        match self.message() {
            FromPlugin::Say(text) => text,
            other => panic!("{other:?}"),
        }
    }

    fn run(&self, command: &str) {
        let message = encode(&ToPlugin::Run { command: command.into(), place: None }).unwrap();
        self.call(Call::ToPlugin { plugin: PLUGIN.into(), message });
    }

    fn ask(&self, command: &str) -> String {
        self.run(command);
        self.say()
    }

    /// Makes a call, and returns its answer. The plugin must be silent until then.
    fn answer(&self, call: Call) -> Answer {
        self.connection.send(Request { id: 8, call });
        loop {
            match self.news.recv_timeout(LONG).unwrap() {
                News::Reply(Reply { id: 8, result }) => return result.unwrap(),
                News::Event(event @ (Event::FromPlugin { .. } | Event::PluginEnded { .. })) => {
                    panic!("{event:?}")
                }
                News::Closed(reason) => panic!("{reason}"),
                _ => {}
            }
        }
    }

    /// Waits for the end of the plugin, and returns the reason.
    fn end(&self) -> String {
        match self.next() {
            Ok(Event::PluginEnded { plugin, reason }) if plugin == PLUGIN => reason,
            other => panic!("{other:?}"),
        }
    }

    /// Closes the window, and waits for the exit of its host.
    fn close(self) {
        drop(self.connection);
        assert_eq!(self.news.iter().last(), Some(News::Closed("The host process exited".into())));
    }

    fn stop(self) {
        self.call(Call::StopPlugin { plugin: PLUGIN.into() });
        assert_eq!(self.end(), "Fixture has stopped");
        self.close();
    }
}

#[test]
fn the_code_of_a_plugin_can_recurse() {
    let data = tempfile::tempdir().unwrap();
    let window = Window::open(data.path(), &package("1.0.0", ""));
    window.start();
    window.say();
    for levels in [100, 7000] {
        assert_eq!(window.ask(&format!("depth {levels}")), "0.5");
    }
}

#[test]
fn a_plugin_with_a_lasting_connection_continues_without_a_window() {
    let (data, package) = (tempfile::tempdir().unwrap(), package("1.0.0", "stays = true"));
    let first = Window::open(data.path(), &package);
    first.start();
    assert_eq!(first.say(), "window 1 in UTC with 80 cells");
    assert_eq!(first.ask("a"), "1 a");
    first.close();

    let second = Window::open(data.path(), &package);
    assert_eq!(second.next(), Ok(Event::PluginWaits { plugin: PLUGIN.into() }));
    second.start();
    assert_eq!(second.say(), "window 2 in UTC with 80 cells", "it is the same run");
    second.stop();

    let third = Window::open(data.path(), &package);
    third.start();
    assert_eq!(third.say(), "window 1 in UTC with 80 cells");
    third.stop();
}

#[test]
fn another_plugin_ends_with_its_window() {
    let (data, package) = (tempfile::tempdir().unwrap(), package("1.0.0", ""));
    let first = Window::open(data.path(), &package);
    first.start();
    assert_eq!(first.say(), "window 1 in UTC with 80 cells");
    first.close();
    let second = Window::open(data.path(), &package);
    second.start();
    assert_eq!(second.say(), "window 1 in UTC with 80 cells");
    second.stop();
}

#[test]
fn the_last_window_has_the_plugin() {
    let (data, package) = (tempfile::tempdir().unwrap(), package("1.0.0", "stays = true"));
    let [first, second] = [(); 2].map(|()| Window::open(data.path(), &package));
    first.start();
    first.say();
    second.start();
    assert_eq!(second.say(), "window 2 in UTC with 80 cells");
    assert_eq!(first.end(), "Another window uses Fixture now");
    first.run("a");
    first.close();
    assert_eq!(second.ask("b"), "2 b");
    second.stop();
}

/// The real code of each plugin that lists the keys after an incomplete key sequence.
#[test]
fn a_plugin_lists_the_keys_that_can_follow() {
    let mut count = 0;
    for folder in plugin_folders(&root().join("plugins")).unwrap() {
        let text = fs::read_to_string(folder.join("plugin.toml")).unwrap();
        let Manifest { id, code, commands, .. } = Manifest::read(&text).unwrap();
        if !commands.iter().any(|command| command.views.iter().any(|view| view == GUIDE)) {
            continue;
        }
        count += 1;
        let wasm = (code.unwrap().wasm, build(&format!("wasm-plugin-{id}")));
        let package = pack(&[("plugin.toml".into(), text.into_bytes()), wasm].into()).unwrap().1;
        let data = tempfile::tempdir().unwrap();
        let window = Window::open(data.path(), &package);
        window.call(Call::StartPlugin { plugin: id.clone(), zone: "UTC".into(), width: 80 });
        let next = ["C-s", "v"].map(|keys| Binding {
            keys: keys.into(),
            command: format!("command-{keys}"),
            help: String::new(),
        });
        let (keys, next) = ("C-x".into(), next.into());
        let pending = Pending { number: 3, keys, next, width: 80, lines: 6 };
        let message = encode(&ToPlugin::Pending(Some(pending))).unwrap();
        window.call(Call::ToPlugin { plugin: id.clone(), message });
        let Ok(Event::FromPlugin { plugin, message }) = window.next() else { panic!("{id}") };
        let FromPlugin::Guide(guide) = decode(&message).unwrap() else { panic!("{id}") };
        assert_eq!((plugin, guide.number), (id, 3));
        let pieces = guide.lines.iter().flat_map(|line| &line.pieces);
        let texts: Vec<_> = pieces.map(|piece| piece.text.as_str()).collect();
        for part in ["C-s", "command-C-s", "v", "command-v"] {
            assert!(texts.contains(&part), "{part} is not in {texts:?}");
        }
        window.close();
    }
    assert!(count > 0);
}

#[test]
fn a_new_version_of_a_plugin_replaces_the_one_that_runs() {
    let data = tempfile::tempdir().unwrap();
    let [old, new] = ["1.0.0", "1.0.1"].map(|version| package(version, "stays = true"));
    let first = Window::open(data.path(), &old);
    first.start();
    first.say();
    let second = Window::open(data.path(), &new);
    second.start();
    assert_eq!(second.say(), "window 1 in UTC with 80 cells");
    assert_eq!(first.end(), "Another window has started another version of Fixture");
    first.close();
    second.stop();
}

#[test]
fn a_plugin_that_ends_can_start_again() {
    let (data, package) = (tempfile::tempdir().unwrap(), package("1.0.0", ""));
    let window = Window::open(data.path(), &package);
    for (command, reason) in
        [("end", "Fixture has ended"), ("fail", "Fixture has ended with an error: no reason")]
    {
        window.start();
        assert_eq!(window.say(), "window 1 in UTC with 80 cells");
        window.run(command);
        assert_eq!(window.end(), reason);
    }
    window.start();
    window.say();
    window.stop();
}

#[test]
fn a_plugin_that_never_waits_can_be_stopped() {
    let (data, package) = (tempfile::tempdir().unwrap(), package("1.0.0", ""));
    let window = Window::open(data.path(), &package);
    window.start();
    window.say();
    window.run("wait");
    let start = Instant::now();
    window.stop();
    // The background host waits for the end of all plugins before it exits.
    let lock = File::open(data.path().join("background/lock")).unwrap();
    while lock.try_lock_shared().is_err() {
        assert!(start.elapsed() < LONG);
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The keys C-x C-s, with a plugin that is in an endless loop and never reads its messages.
#[test]
fn a_save_never_waits_for_a_plugin() {
    let (data, package) = (tempfile::tempdir().unwrap(), package("1.0.0", ""));
    let window = Window::open(data.path(), &package);
    let path = data.path().join("a.txt");
    fs::write(&path, "one").unwrap();
    let opened = window.answer(Call::Open { path: path.to_str().unwrap().into() });
    let Answer::Opened { file, .. } = opened else { panic!("{opened:?}") };
    window.start();
    window.say();
    window.run("wait");
    let help = "Formats the file, if its language has a formatter, and saves it.".into();
    let save = Binding { keys: "C-s".into(), command: "save".into(), help };
    let next = vec![save; 100];
    let pending = Pending { number: 1, keys: "C-x".into(), next, width: 80, lines: 6 };
    let message = encode(&ToPlugin::Pending(Some(pending))).unwrap();
    // Together, the messages are larger than the buffers of all pipes and sockets.
    for _ in 0..300 {
        window.call(Call::ToPlugin { plugin: PLUGIN.into(), message: message.clone() });
    }
    let change = Change::new(vec![Edit::new(0..3, "two")]).unwrap();
    window.call(Call::Edit { file, change });
    assert_eq!(window.answer(Call::Save { file, overwrite: false }), Answer::Done);
    assert_eq!(fs::read_to_string(&path).unwrap(), "two");
    window.stop();
}

#[test]
fn a_plugin_starts_only_with_its_rights() {
    let data = tempfile::tempdir().unwrap();
    let package = package("1.0.0", "rights = ['network', 'local']");
    let window = Window::open(data.path(), &package);
    window.start();
    let rights = vec!["network".to_owned(), "local".to_owned()];
    let missing = |rights| {
        let (plugin, name) = (PLUGIN.into(), "Fixture".into());
        Err(Problem::RightsMissing { plugin, name, rights })
    };
    assert_eq!(window.next(), missing(rights));
    let allow = |rights: &[&str]| {
        let rights = rights.iter().map(|right| (*right).to_owned()).collect();
        window.call(Call::AllowRights { plugin: PLUGIN.into(), rights });
    };
    allow(&["sound"]);
    assert_eq!(window.next(), Err(Problem::UnknownPlugin), "the manifest does not have this one");
    allow(&["network"]);
    window.start();
    assert_eq!(window.next(), missing(vec!["local".into()]));
    allow(&["local"]);
    window.start();
    window.say();
    window.stop();
}

#[test]
fn a_plugin_from_a_file_has_no_rights_of_the_installed_one() {
    let data = tempfile::tempdir().unwrap();
    let rights = || vec!["local".to_owned()];
    let allow = || Call::AllowRights { plugin: PLUGIN.into(), rights: rights() };
    let missing = |name: &str| {
        let (plugin, name) = (PLUGIN.into(), name.into());
        Err(Problem::RightsMissing { plugin, name, rights: rights() })
    };
    let released = Window::open(data.path(), &package("1.0.0", "rights = ['local']"));
    released.call(allow());
    released.start();
    released.say();
    released.stop();

    let built = package("1.0.1", "rights = ['local']");
    let window = Window::with(data.path(), shared::bring_file(&built), &[]);
    window.start();
    assert_eq!(window.next(), missing("Fixture"));
    window.call(allow());
    window.start();
    window.say();
    // Another build of the same version asks again, and ends the code of the old one.
    let changed = package("1.0.1", "rights = ['local']\nstays = true");
    for call in shared::bring_file(&changed) {
        window.call(call);
    }
    window.start();
    assert_eq!(window.next(), missing("Fixture"));
    window.close();
}

#[test]
fn a_plugin_uses_only_what_it_may() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    for (rights, result) in [("", "PermissionDenied"), ("rights = ['local']", "connected")] {
        let (data, package) = (tempfile::tempdir().unwrap(), package("1.0.0", rights));
        let window = Window::open(data.path(), &package);
        window.call(Call::AllowRights { plugin: PLUGIN.into(), rights: vec!["local".into()] });
        if rights.is_empty() {
            assert_eq!(window.next(), Err(Problem::UnknownPlugin));
        }
        window.start();
        window.say();
        assert_eq!(window.ask(&format!("connect {address}")), result);
        assert_eq!(window.ask("connect 192.0.2.1:9"), "PermissionDenied");
        assert_eq!(window.ask("secret"), "Err(NotAllowed)");
        assert_eq!(window.ask("arguments"), "3 words, Some(NotFound)");
        window.stop();
    }
}

#[test]
fn a_plugin_reads_the_file_that_the_user_selects() {
    let (data, package) = (tempfile::tempdir().unwrap(), package("1.0.0", ""));
    let window = Window::open(data.path(), &package);
    window.start();
    window.say();
    window.run("ask");
    assert!(matches!(window.message(), FromPlugin::Ask { .. }));
    let path = data.path().join("a.txt");
    fs::write(&path, "abcdef").unwrap();
    let open = |path: &Path| {
        let (plugin, path) = (PLUGIN.into(), path.to_str().unwrap().into());
        window.call(Call::OpenForPlugin { plugin, question: 7, path, is_folder: false });
    };
    open(&path);
    assert_eq!(window.say(), "Ok(Content(3))");
    open(&data.path().join("missing"));
    assert_eq!(window.say(), "The file does not exist");
    window.stop();
}

#[test]
fn a_plugin_reads_a_selected_folder_also_in_the_next_session() {
    let (data, package) = (tempfile::tempdir().unwrap(), package("1.0.0", ""));
    let top = tempfile::tempdir().unwrap();
    let top = dunce::canonicalize(top.path()).unwrap();
    let folder = top.join("papers");
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("a.txt"), "abcdef").unwrap();
    fs::write(top.join("b.txt"), "abcdef").unwrap();
    let part = |name: &Path| format!("part {}", name.to_str().unwrap());
    let outside = format!("{} is not in the project", top.join("b.txt").display());

    let window = Window::open(data.path(), &package);
    window.start();
    window.say();
    window.run("ask-folder");
    assert!(matches!(window.message(), FromPlugin::Ask { .. }));
    let select = |path: &Path| {
        let (plugin, path) = (PLUGIN.into(), path.to_str().unwrap().into());
        window.call(Call::OpenForPlugin { plugin, question: 8, path, is_folder: true });
        window.say()
    };
    assert_eq!(select(&folder.join("a.txt")), "This is not a folder");
    assert_eq!(select(&folder), folder.to_str().unwrap());
    assert_eq!(window.ask(&part(&folder.join("a.txt"))), "Ok(Content(3))");
    assert_eq!(window.ask(&part(&top.join("b.txt"))), outside);
    window.stop();
    wait_for_exit(data.path());

    let window = Window::open(data.path(), &package);
    window.start();
    window.say();
    assert_eq!(window.ask(&part(&folder.join("a.txt"))), "Ok(Content(3))");
    // The user takes the approvals back.
    fs::remove_file(data.path().join("allowed")).unwrap();
    assert!(window.ask(&part(&folder.join("a.txt"))).ends_with("is not in the project"));
    window.stop();
}

/// Waits until the background host has exited.
fn wait_for_exit(data: &Path) {
    let lock = File::open(data.join("background/lock")).unwrap();
    let end = Instant::now() + LONG;
    while lock.try_lock_shared().is_err() {
        assert!(Instant::now() < end);
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn the_background_host_exits_after_its_last_plugin() {
    let (data, package) = (tempfile::tempdir().unwrap(), package("1.0.0", "stays = true"));
    let window = Window::open(data.path(), &package);
    window.start();
    window.say();
    let lock = File::open(data.path().join("background/lock")).unwrap();
    assert!(lock.try_lock_shared().is_err());
    window.stop();
    wait_for_exit(data.path());
}

/// Returns the files with compiled code and the time of the last change to each.
fn compiled(folder: &Path) -> Vec<(PathBuf, SystemTime)> {
    let mut files = Vec::new();
    for entry in fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files.extend(compiled(&path));
        } else if path.extension().is_none() {
            files.push((path.clone(), path.metadata().unwrap().modified().unwrap()));
        }
    }
    files
}

#[test]
fn the_code_of_a_plugin_is_compiled_only_once() {
    let (data, package) = (tempfile::tempdir().unwrap(), package("1.0.0", ""));
    let files = || {
        let window = Window::open(data.path(), &package);
        window.start();
        assert_eq!(window.say(), "window 1 in UTC with 80 cells");
        window.stop();
        wait_for_exit(data.path());
        compiled(&data.path().join("compiled"))
    };
    let first = files();
    assert_eq!(first.len(), 1);
    assert_eq!(files(), first);
}

#[test]
fn a_plugin_without_code_cannot_start() {
    let data = tempfile::tempdir().unwrap();
    let window = Window::open(data.path(), &shared::bare("1.0.0", None));
    window.call(Call::StartPlugin { plugin: "rust".into(), zone: "UTC".into(), width: 80 });
    assert_eq!(window.next(), Err(Problem::UnknownPlugin));
    window.close();
    assert!(!data.path().join("background").exists());
}
