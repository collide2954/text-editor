#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

use std::fs;
use std::process::Command;
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use text_editor_protocol::Call;
use text_editor_window::{Connection, Editor, Effect, Key, News};

const LONG: Duration = Duration::from_secs(20);

fn start() -> (Connection, Receiver<News>) {
    let (sender, news) = channel();
    let host = Command::new(env!("CARGO_BIN_EXE_text-editor-host"));
    let connection = Connection::start(
        || Ok(host),
        move |news| {
            let _ = sender.send(news);
        },
    );
    (connection, news)
}

fn settle(editor: &mut Editor, connection: &Connection, news: &Receiver<News>, all: Vec<Effect>) {
    for effect in all {
        let Effect::Send(request) = effect else { continue };
        let is_edit = matches!(request.call, Call::Edit { .. });
        connection.send(request);
        if is_edit {
            continue;
        }
        let News::Reply(reply) = news.recv_timeout(LONG).unwrap() else { panic!("no reply") };
        let effects = editor.receive(reply);
        settle(editor, connection, news, effects);
    }
}

#[test]
fn an_editor_changes_a_file_through_a_real_host() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("a.txt");
    fs::write(&path, "two\n").unwrap();
    let (connection, news) = start();
    let mut editor = Editor::default();
    let effects = editor.open(path.to_str().unwrap());
    settle(&mut editor, &connection, &news, effects);
    for key in ["o", "n", "e", "RET", "C-x", "C-s"] {
        let effects = editor.press(key.parse::<Key>().unwrap());
        settle(&mut editor, &connection, &news, effects);
    }
    assert_eq!(fs::read_to_string(&path).unwrap(), "one\ntwo\n");
    assert!(!editor.is_modified());
}

#[test]
fn the_host_ends_with_its_connection() {
    let (connection, news) = start();
    drop(connection);
    assert_eq!(news.recv_timeout(LONG).unwrap(), News::Closed("The host has ended".into()));
}

#[test]
fn a_host_that_is_not_there_is_reported() {
    let (sender, news) = channel();
    let missing = || Ok(Command::new("text-editor-host-that-is-not-there"));
    let _connection = Connection::start(missing, move |news| {
        let _ = sender.send(news);
    });
    let News::Closed(reason) = news.recv_timeout(LONG).unwrap() else { panic!("a reply") };
    assert!(reason.starts_with("The host did not start"), "{reason}");
}

#[cfg(unix)]
#[test]
fn a_host_is_copied_once_and_then_starts() {
    use text_editor_window::{install, start_command};
    let home = tempfile::tempdir().unwrap();
    let shell = || {
        let mut shell = Command::new("sh");
        shell.env("HOME", home.path()).arg("-c");
        shell
    };
    let program = fs::read(env!("CARGO_BIN_EXE_text-editor-host")).unwrap();
    assert!(install(shell, &program).unwrap());
    assert!(!install(shell, &program).unwrap());
    let (sender, news) = channel();
    let host = start_command(shell(), &program);
    let connection = Connection::start(
        || Ok(host),
        move |news| {
            let _ = sender.send(news);
        },
    );
    drop(connection);
    assert_eq!(news.recv_timeout(LONG).unwrap(), News::Closed("The host has ended".into()));
}
