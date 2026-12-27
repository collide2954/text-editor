#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod shared;

use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use text_editor_protocol::{Call, LONGEST_FRAME, Request};
use text_editor_window::{Connection, Editor, Effect, Key, Kind, News, PluginJob, PluginNews};

const LONG: Duration = Duration::from_secs(20);

/// Starts a host with its data in a folder.
fn start_in(data: &Path) -> (Connection, Receiver<News>) {
    let (sender, news) = channel();
    let mut host = Command::new(env!("CARGO_BIN_EXE_text-editor-host"));
    host.env("TEXT_EDITOR_DATA", data);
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
        let reply = loop {
            match news.recv_timeout(LONG).unwrap() {
                News::Reply(reply) => break reply,
                News::Event(event) => {
                    editor.hear(event);
                }
                News::Closed(reason) => panic!("{reason}"),
            }
        };
        let effects = editor.receive(reply);
        settle(editor, connection, news, effects);
    }
}

#[test]
fn an_editor_changes_a_file_through_a_real_host() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("a.txt");
    fs::write(&path, "two\n").unwrap();
    let (connection, news) = start_in(folder.path());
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

/// Opens a file, and then takes its plugin and waits for a comment in the first line.
fn colored(folder: &Path, plugin: &str, name: &str, text: &str) -> Editor {
    let path = folder.join(name);
    fs::write(&path, text).unwrap();
    let (connection, news) = start_in(folder);
    let mut editor = Editor::default();
    let effects = editor.open(path.to_str().unwrap());
    settle(&mut editor, &connection, &news, effects);
    let package = shared::plugin(plugin);
    let mut effects = editor.set_plugins(vec![shared::version(&package)]);
    let is_colored = |editor: &mut Editor| {
        let parts = &editor.screen(9, 40).rows[0].parts;
        parts.iter().any(|part| part.kind == Some(Kind::Comment))
    };
    while !is_colored(&mut editor) {
        for effect in std::mem::take(&mut effects) {
            match effect {
                Effect::Send(request) => connection.send(request),
                Effect::Plugins(PluginJob::Read(_)) => {
                    effects.extend(editor.hear_plugins(PluginNews::Package(package.clone())));
                }
                other => panic!("{other:?}"),
            }
        }
        if effects.is_empty() {
            match news.recv_timeout(LONG).unwrap() {
                News::Reply(reply) => effects = editor.receive(reply),
                News::Event(event) => effects = editor.hear(event),
                News::Closed(reason) => panic!("{reason}"),
            }
        }
    }
    editor
}

#[test]
fn an_open_file_gets_the_colors_of_a_new_plugin() {
    let folder = tempfile::tempdir().unwrap();
    colored(folder.path(), "rust", "a.rs", "// a\n");
}

/// Presses keys and returns the text after them.
fn press(editor: &mut Editor, keys: &str) -> String {
    for key in keys.split(' ') {
        editor.press(key.parse().unwrap());
    }
    editor.document().text().to_string()
}

const CODE: &str = r##"fn a() { // {
    let b = r#"
{
  (
"#;
    /* {
     } */
    c('{', "}}"); // {
    d({ // why
        e
    });
}
"##;

#[test]
fn code_is_indented_by_the_brackets_that_the_grammar_finds() {
    let folder = tempfile::tempdir().unwrap();
    let mut editor = colored(folder.path(), "rust", "a.rs", CODE);
    let mut press = |keys: &str| press(&mut editor, keys);
    assert_eq!(press("C-x h TAB"), CODE);
    let changed = |old: &str, new: &str| CODE.replacen(old, new, 1);
    assert_eq!(press("M-< down down end RET }"), changed("\n{\n", "\n{\n}\n"));
    press("C-z C-z");
    assert_eq!(press("M-< end RET x"), changed("// {\n", "// {\n    x\n"));
    press("C-z C-z");
    assert_eq!(press("M-> up RET }"), changed("});\n}", "});\n\n}}"));
}

#[test]
fn an_html_file_is_indented_by_its_tags_and_its_scripts() {
    const PAGE: &str = "<!-- ( -->
<ul>
  <li class=\"a\">:(</li>
</ul>
<script>
  if (a < b) {
    c(\"</li> {\");
  }
</script>
";
    let folder = tempfile::tempdir().unwrap();
    let mut editor = colored(folder.path(), "html", "a.html", PAGE);
    let mut press = |keys: &str| press(&mut editor, keys);
    let changed = |old: &str, new: &str| PAGE.replacen(old, new, 1);
    assert_eq!(press("C-x h TAB"), PAGE);
    let list = "<ul>\n  <b>\n    c\n  </b>\n";
    assert_eq!(press("M-< down end RET < b > RET c RET < / b >"), changed("<ul>\n", list));
    press("C-/ C-/ C-/ C-/ C-/ C-/ C-/ C-/");
    let line = "  <li class=\"a\">:(</li>";
    let comment = format!("  <!-- {} -->", line.trim_start());
    assert_eq!(press("C-x C-r"), PAGE);
    assert_eq!(press("M-< down down M-;"), changed(line, &comment));
    assert_eq!(press("M-;"), PAGE);
    assert_eq!(press("down down down M-;"), changed("if (a", "// if (a"));
}

#[test]
fn a_component_is_indented_by_its_elements_and_its_brackets() {
    const COMPONENT: &str = "// a
const a = (b: C<D>) => (
  <Menu.Item
    e={\"{\"}
  >
    {f < 1 ? <g /> : (
      <h>i</h>
    )}
  </Menu.Item>
);
";
    let folder = tempfile::tempdir().unwrap();
    let mut editor = colored(folder.path(), "typescript", "a.tsx", COMPONENT);
    let mut press = |keys: &str| press(&mut editor, keys);
    assert_eq!(press("C-x h TAB"), COMPONENT);
    let changed = |old: &str, new: &str| COMPONENT.replacen(old, new, 1);
    assert_eq!(press("M-> up up M-;"), changed("</Menu.Item>", "{/* </Menu.Item> */}"));
    assert_eq!(press("M-;"), COMPONENT);
    let child = "{/* {f < 1 ? <g /> : ( */}";
    assert_eq!(press("up up up M-;"), changed("{f < 1 ? <g /> : (", child));
}

#[test]
fn the_host_ends_with_its_connection() {
    let folder = tempfile::tempdir().unwrap();
    let (connection, news) = start_in(folder.path());
    drop(connection);
    assert_eq!(news.recv_timeout(LONG).unwrap(), News::Closed("The host process exited".into()));
}

#[test]
fn a_call_that_is_too_long_gets_an_answer_and_the_host_continues() {
    let folder = tempfile::tempdir().unwrap();
    let (connection, news) = start_in(folder.path());
    let path = folder.path().join("a.txt").to_str().unwrap().to_owned();
    for (id, length) in [(1, LONGEST_FRAME as usize), (2, 3)] {
        let (path, text) = (path.clone(), "x".repeat(length));
        let call = Call::SaveAs { file: None, path, text, overwrite: false };
        connection.send(Request { id, call });
        let reply = loop {
            match news.recv_timeout(LONG).unwrap() {
                News::Reply(reply) => break reply,
                News::Event(_) => {}
                News::Closed(reason) => panic!("{reason}"),
            }
        };
        assert_eq!((reply.id, reply.result.is_ok()), (id, id == 2), "{:?}", reply.result);
    }
    assert_eq!(fs::read_to_string(path).unwrap(), "xxx");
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

/// The host could go on for ever, and nobody would know why nothing happens.
#[cfg(unix)]
#[test]
fn a_host_that_nobody_understands_is_ended_and_reported() {
    let (sender, news) = channel();
    let _connection = Connection::start(
        || {
            let mut host = Command::new("sh");
            host.args(["-c", "printf '\\377\\377\\377\\377'; exec sleep 60"]);
            Ok(host)
        },
        move |news| {
            let _ = sender.send(news);
        },
    );
    let Ok(News::Closed(reason)) = news.recv_timeout(Duration::from_secs(20)) else {
        panic!("the end is not told")
    };
    assert_eq!(reason, "The connection to the host failed: the message is too long");
}
