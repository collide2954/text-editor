//! Tests of the whole plugin, from the commands of the user to the data for the server.
#![expect(clippy::unwrap_used, clippy::cast_possible_truncation, reason = "this is a test")]

mod editor;

use std::time::Duration;

use text_editor_interface::{
    Document, DocumentEvent, DocumentId, Form, ToPlugin, ViewId, skeleton,
};
use text_editor_plugin::Manifest;
use tokio::time::advance;

use editor::{FILE, PANE, with};

const TWO: &str =
    "GET http://localhost:8080/one\n\n###\nPOST http://localhost:8080/two\n\n{\"a\": 1}\n";
const OK: &str = "HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok";
const WITH_TOKEN: &str =
    "@host = https://api.example.com\nGET {{host}}/me\nAuthorization: Bearer {{token}}\n";
const KEPT: &str = "token for https://api.example.com";

#[tokio::test(start_paused = true)]
async fn a_request_runs_from_its_button_to_the_response_below_it() {
    with(TWO, async |editor| {
        assert_eq!(editor.labels(), ["Send", "Send"]);
        assert_eq!(editor.buttons[1].position, 35);
        editor.run("http-send", "{\"a\"").await;
        assert_eq!(editor.connections.len(), 1);
        assert_eq!(editor.connections[0].address, "http://localhost:8080");
        let sent = editor.sent();
        assert!(sent.starts_with("POST /two HTTP/1.1\r\nHost: localhost:8080\r\n"), "{sent}");
        assert!(sent.ends_with("\r\nContent-Length: 8\r\n\r\n{\"a\": 1}"), "{sent}");
        assert_eq!((editor.labels(), &*editor.state), (vec!["Send", "Stop"], "run"));
        let lines = editor.blocks[0].lines.as_deref().unwrap();
        assert!(lines.iter().all(skeleton::is_pending), "bars stand for the response: {lines:?}");

        advance(Duration::from_millis(1500)).await;
        editor
            .receive("HTTP/1.1 404 Not Found\r\nContent-Type: application/json\r\n\r\n{\"b\":")
            .await;
        assert_eq!(editor.state, "run");
        editor.receive("[]}").await;
        editor.hang_up().await;
        assert_eq!((editor.labels(), &*editor.state), (vec!["Send", "Send"], ""));
        let block = editor.block(0);
        assert_eq!(
            block,
            ["404 Not Found  1.5 s  8 bytes  application/json", "{", "  \"b\": []", "}"]
        );
        assert_eq!(editor.blocks[0].position, 67);
        assert!(!editor.connections[0].is_open);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn only_a_command_sends_a_request() {
    with(TWO, async |editor| {
        editor.edit("one", "1").await;
        editor.tell(ToPlugin::Resized { width: 50 });
        editor.open("/p/b.http").await;
        for command in ["http-stop", "http-fold", "http-response", "http-forget"] {
            editor.run(command, "GET").await;
        }
        assert!(editor.connections.is_empty());
        assert_eq!(
            editor.said,
            [
                "No request is running",
                "No response to this request yet",
                "No response to this request yet",
                "This request does not have hidden values",
            ]
        );
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_command_outside_of_a_request_says_so() {
    with("# nothing\n###\nPOST a\nb\n", async |editor| {
        editor.run("http-send", "# nothing").await;
        editor.run("http-send", "POST").await;
        assert_eq!(editor.said[0], "The cursor is not in a request");
        assert!(editor.said[1].starts_with("Line 4 is not a header"));
        assert!(editor.connections.is_empty());
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_secret_is_only_for_its_server_and_no_text_contains_it() {
    with(WITH_TOKEN, async |editor| {
        editor.run("http-send", "GET").await;
        assert_eq!(editor.asked(), "token for https://api.example.com: ");
        editor.write_hidden("s3c/ret").await;
        assert_eq!(editor.asked(), "Keep token for https://api.example.com in the keyring?");
        assert!(editor.connections.is_empty());
        editor.confirm(true).await;
        assert_eq!(editor.keyring.as_ref().unwrap()[KEPT], "s3c/ret");
        assert_eq!(editor.connections[0].address, "https://api.example.com:443");
        assert!(editor.sent().contains("\r\nAuthorization: Bearer s3c/ret\r\n"));
        let body = "s3c/ret s3c%2Fret";
        let response = format!("HTTP/1.1 200 s3c/ret\r\nX-Token: s3c/ret\r\n\r\n{body}");
        editor.receive(response).await;
        editor.hang_up().await;
        assert_eq!(editor.block(0)[1], "*** ***");
        editor.run("http-response", "GET").await;
        assert!(editor.page().contains(&"X-Token: ***".to_owned()), "{:?}", editor.page());

        // The value stays in the memory.
        editor.run("http-send", "GET").await;
        assert_eq!((editor.asked(), editor.connections.len()), ("", 2));
        // Another window gets it from the keyring.
        editor.attach().await;
        editor.run("http-send", "GET").await;
        assert_eq!((editor.asked(), editor.connections.len()), ("", 3));
        // Another server does not get it.
        editor.edit("api.example.com", "evil.example.com").await;
        editor.run("http-send", "GET").await;
        assert_eq!(editor.asked(), "token for https://evil.example.com: ");
        editor.answer(None).await;
        editor.edit("https://evil", "http://api").await;
        editor.edit("http://api", "http://{{sub}}").await;
        editor.run("http-send", "GET").await;
        assert_eq!(editor.asked(), "sub: ");
        editor.write("api").await;
        assert_eq!(editor.asked(), "token for http://api.example.com: ");
        editor.answer(None).await;
        assert_eq!(editor.connections.len(), 3);
        let window = String::from_utf8_lossy(&editor.window).into_owned();
        assert!(!window.contains("s3c/ret") && !window.contains("s3c%2Fret"));
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_hidden_value_can_be_forgotten() {
    with(WITH_TOKEN, async |editor| {
        editor.keyring.as_mut().unwrap().insert(KEPT.into(), "old".into());
        editor.run("http-send", "GET").await;
        assert!(editor.sent().contains("Bearer old"));
        editor.receive("HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\n\r\n").await;
        assert_eq!(editor.block(0)[1], "M-x http-forget removes the hidden values of this request");
        editor.run("http-forget", "GET").await;
        assert_eq!(editor.said, [format!("Removed {KEPT}")]);
        assert_eq!(editor.keyring.as_ref().unwrap().len(), 0);
        editor.run("http-send", "GET").await;
        editor.write_hidden("new").await;
        editor.confirm(false).await;
        assert!(editor.sent().contains("Bearer new"));
        assert_eq!(editor.keyring.as_ref().unwrap().len(), 0);
        // A stored value can be removed before the first request.
        editor.attach().await;
        editor.keyring.as_mut().unwrap().insert(KEPT.into(), "old".into());
        editor.run("http-forget", "GET").await;
        assert_eq!(editor.keyring.as_ref().unwrap().len(), 0);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_system_without_a_keyring_keeps_a_secret_only_in_the_memory() {
    with(WITH_TOKEN, async |editor| {
        editor.keyring = None;
        editor.run("http-send", "GET").await;
        editor.write_hidden("abc").await;
        assert_eq!((editor.asked(), editor.connections.len()), ("", 1));
        editor.run("http-send", "GET").await;
        assert_eq!((editor.asked(), editor.connections.len()), ("", 2));
        editor.run("http-forget", "GET").await;
        let reason = "The system does not have a keyring";
        assert_eq!(editor.said, [format!("Removed {KEPT} only from the memory: {reason}")]);
        editor.run("http-send", "GET").await;
        editor.write_hidden("abc").await;
        // Another window does not have the value.
        editor.attach().await;
        editor.run("http-send", "GET").await;
        assert_eq!((editor.asked().is_empty(), editor.connections.len()), (false, 3));
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_secret_in_the_name_of_the_server_is_never_stored() {
    with("GET https://{{key}}.example.com/", async |editor| {
        editor.run("http-send", "GET").await;
        assert_eq!(editor.asked(), "key: ");
        editor.refusal = Some("The server abc.example.com was not found".into());
        // The name of a server has only small letters.
        editor.write_hidden("ABC").await;
        assert_eq!(editor.connections[0].address, "https://abc.example.com:443");
        assert!(editor.block(0)[0].starts_with("The server *** was not found"));
        assert_eq!(editor.keyring.as_ref().unwrap().len(), 0);
    })
    .await;
}

/// The text after a `/` in the password would be the path, and the user `ada` the server.
#[tokio::test(start_paused = true)]
async fn a_secret_cannot_change_the_server() {
    with("GET https://ada:{{password}}@api.example.com/", async |editor| {
        editor.run("http-send", "GET").await;
        assert_eq!(editor.asked(), "password for https://api.example.com: ");
        editor.write_hidden("12/x").await;
        editor.confirm(false).await;
        assert!(editor.connections.is_empty());
        let reason = "The value of password would change the server. Write {{%password}} instead";
        assert_eq!(editor.said, [reason]);
        editor.edit("{{password}}", "{{%password}}").await;
        editor.run("http-send", "GET").await;
        assert_eq!(editor.connections[0].address, "https://api.example.com:443");
        assert!(editor.sent().contains("\r\nAuthorization: Basic YWRhOjEyL3g=\r\n"));
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_visible_value_is_entered_each_time_with_the_last_one() {
    let text = "# @prompt id The number of the item\nGET http://a/{{id}}?{{size}}";
    with(text, async |editor| {
        editor.run("http-send", "GET").await;
        assert_eq!(editor.asked(), "The number of the item: ");
        editor.write("5").await;
        assert_eq!(editor.asked(), "size: ");
        editor.write("").await;
        assert!(editor.sent().starts_with("GET /5? HTTP/1.1"));
        editor.run("http-send", "GET").await;
        let (_, _, form) = editor.question.as_ref().unwrap();
        assert_eq!(*form, Form::Text { initial: "5".into() });
        // A new command replaces the question of the one before it.
        editor.run("http-stop", "GET").await;
        editor.run("http-send", "GET").await;
        assert_eq!(editor.asked(), "The number of the item: ");
        assert_eq!(editor.connections.len(), 1);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_request_can_use_an_earlier_response() {
    let text = "\
# @name login
POST http://a/login
###
GET http://a/me
Authorization: Bearer {{login.response.body.$.token}}
";
    with(text, async |editor| {
        editor.run("http-send", "GET").await;
        assert_eq!(editor.said, ["Send login first"]);
        assert!(editor.connections.is_empty());
        editor.run("http-send", "POST").await;
        editor.receive("HTTP/1.1 200 OK\r\n\r\n{\"token\": \"a1b2\"}").await;
        editor.hang_up().await;
        editor.run("http-send", "GET").await;
        assert!(editor.sent().contains("\r\nAuthorization: Bearer a1b2\r\n"));
        editor.receive("HTTP/1.1 200 OK\r\nContent-Length: 6\r\n\r\n[a1b2]").await;
        assert_eq!(editor.block(1)[1], "[***]");
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_running_request_stops() {
    with(TWO, async |editor| {
        editor.run("http-send", "GET").await;
        editor.run("http-send", "POST").await;
        assert_eq!(editor.labels(), ["Stop", "Stop"]);
        advance(Duration::from_secs(2)).await;
        editor.run("http-stop", "GET").await;
        assert_eq!((editor.labels(), &*editor.state), (vec!["Send", "Stop"], "run"));
        assert_eq!(editor.block(0), ["Stopped  2.0 s"]);
        assert!(!editor.connections[0].is_open && editor.connections[1].is_open);
        // The other one runs, so the command stops that.
        editor.run("http-stop", "GET").await;
        assert_eq!(editor.labels(), ["Send", "Send"]);
        assert!(!editor.connections[1].is_open);
        // It also ends a connection that is not open yet.
        editor.refusal = Some(String::new());
        editor.run("http-send", "GET").await;
        assert_eq!(editor.labels(), ["Stop", "Send"]);
        editor.run("http-stop", "GET").await;
        assert!(!editor.connections[2].is_open);
        assert_eq!(editor.said, [""; 0]);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_new_run_replaces_the_one_before_it() {
    with(TWO, async |editor| {
        editor.run("http-send", "GET").await;
        editor.run("http-send", "GET").await;
        assert!(!editor.connections[0].is_open && editor.connections[1].is_open);
        assert_eq!(editor.labels(), ["Stop", "Send"]);
        editor.receive(OK).await;
        assert_eq!(editor.block(0)[1..], ["ok"]);
        // The last response stays until the next one.
        editor.run("http-send", "GET").await;
        assert_eq!(
            (editor.block(0)[1..].to_vec(), editor.blocks[0].is_old),
            (vec!["ok".into()], true)
        );
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_slow_server_ends_after_the_time_of_the_request() {
    with("# @timeout 3 s\nGET http://a", async |editor| {
        editor.run("http-send", "GET").await;
        advance(Duration::from_secs(4)).await;
        editor.settle().await;
        assert!(
            editor.block(0)[0].starts_with("The server did not respond"),
            "{:?}",
            editor.block(0)
        );
        assert!(!editor.connections[0].is_open);

        editor.run("http-send", "GET").await;
        editor.receive(&OK[..OK.len() - 1]).await;
        advance(Duration::from_secs(4)).await;
        editor.settle().await;
        let first = &editor.block(0)[0];
        assert!(first.starts_with("The response did not end in time"), "{first:?}");
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_response_is_old_after_a_change_of_its_request() {
    with(TWO, async |editor| {
        editor.run("http-send", "GET").await;
        editor.edit("one", "1").await;
        editor.receive(OK).await;
        assert!(editor.blocks[0].is_old);
        editor.run("http-response", "GET").await;
        assert!(editor.page()[1].ends_with("  outdated"));
        editor.edit("/1", "/one").await;
        assert!(!editor.blocks[0].is_old);
        assert!(!editor.page()[1].ends_with("  outdated"));
        // The request is gone, and its connection closes.
        editor.run("http-send", "GET").await;
        editor.edit("GET http://localhost:8080/one", "").await;
        assert!(editor.blocks.is_empty() && editor.pane.is_none());
        assert!(!editor.connections[1].is_open);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn the_pane_shows_the_latest_response() {
    with(TWO, async |editor| {
        editor.run("http-send", "GET").await;
        editor.receive("HTTP/1.1 200 OK\r\nA: 1\r\nContent-Length: 2\r\n\r\nok").await;
        assert!(editor.pane.is_none());
        editor.run("http-response", "GET").await;
        let expected = [
            "GET http://localhost:8080/one",
            "200 OK  1 ms  2 bytes",
            "A: 1",
            "Content-Length: 2",
            "",
            "ok",
        ];
        let page = editor.page();
        assert_eq!(
            (&page[0], &page[2..]),
            (
                &expected[0].to_owned(),
                &expected[2..].iter().map(|own| (*own).to_owned()).collect::<Vec<_>>()[..]
            )
        );
        editor.run("http-send", "POST").await;
        assert_eq!(editor.page()[0], "GET http://localhost:8080/one");
        editor.receive(OK).await;
        assert_eq!(editor.page()[0], "POST http://localhost:8080/two");
        editor.run_in_pane("http-send").await;
        assert!(editor.sent().starts_with("POST /two"));
        editor.run_in_pane("http-stop").await;
        assert!(editor.page()[1].starts_with("Stopped"));
        editor.tell(ToPlugin::Closed { view: PANE });
        editor.pane = None;
        editor.run("http-send", "GET").await;
        editor.receive(OK).await;
        assert!(editor.pane.is_none());
        editor.run("http-response", "GET").await;
        editor.tell(ToPlugin::Document(DocumentEvent::Closed { document: FILE }));
        editor.settle().await;
        assert!(editor.pane.is_none());
        editor.tell(ToPlugin::Closed { view: ViewId(9) });
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_response_folds() {
    with(TWO, async |editor| {
        editor.run("http-send", "GET").await;
        editor.receive(OK).await;
        editor.run("http-fold", "GET").await;
        assert!(editor.blocks[0].is_folded);
        editor.run("http-fold", "GET").await;
        assert!(!editor.blocks[0].is_folded);
        editor.run("http-fold", "GET").await;
        editor.run("http-send", "GET").await;
        assert!(!editor.blocks[0].is_folded);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_body_comes_from_a_file_of_the_project() {
    let text = "POST http://a\n\n<@ ./data/{{name}}.json\n###\nPUT http://a\n\n< ../b\n###\nPATCH http://a\n\n< /p/c";
    with(text, async |editor| {
        editor.files.insert("/p/./data/a.json".into(), "{\"id\": {{id}}}".into());
        editor.files.insert("/p/c".into(), "{{id}}".into());
        editor.run("http-send", "POST").await;
        editor.write("a").await;
        assert_eq!(editor.asked(), "id: ");
        editor.write("7").await;
        assert!(editor.sent().ends_with("\r\n\r\n{\"id\": 7}"), "{}", editor.sent());
        editor.run("http-send", "PUT").await;
        assert_eq!(editor.said, ["/p/../b does not exist"]);
        editor.run("http-send", "PATCH").await;
        assert!(editor.sent().ends_with("\r\n\r\n{{id}}"));
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn an_error_about_a_file_does_not_have_the_secret_in_its_path() {
    with("POST http://a\n\n< ./{{key}}.json", async |editor| {
        editor.keyring = None;
        editor.run("http-send", "POST").await;
        editor.write_hidden("abc").await;
        assert_eq!(editor.said, ["/p/./***.json does not exist"]);
        assert!(editor.connections.is_empty());
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_request_with_a_note_needs_a_yes() {
    with("# @note\nDELETE http://a/{{password}}\n\n> {% x %}", async |editor| {
        editor.keyring = None;
        editor.run("http-send", "DELETE").await;
        editor.write_hidden("abc").await;
        assert_eq!(editor.asked(), "Send DELETE http://a/***?");
        editor.confirm(false).await;
        assert!(editor.connections.is_empty());
        editor.run("http-send", "DELETE").await;
        editor.confirm(true).await;
        editor.receive(OK).await;
        assert!(editor.block(0)[1].starts_with("The plugin ignores the scripts"));
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_damaged_response_is_an_error() {
    with(TWO, async |editor| {
        for (data, reason) in [
            ("HTTP/1.1 200", "The connection ended before the end of the response"),
            ("HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\nshort", "The connection ended before"),
            ("\0\0\0", "The response of the server is damaged"),
            (
                "HTTP/1.1 200 OK\r\nContent-Length: 99999999\r\n\r\n",
                "The response is larger than 8.0M",
            ),
        ] {
            editor.run("http-send", "GET").await;
            editor.receive(data).await;
            if editor.connections.last().unwrap().is_open {
                editor.hang_up().await;
            }
            assert!(editor.block(0)[0].starts_with(reason), "{data}: {:?}", editor.block(0));
        }
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn the_oldest_responses_leave_when_all_are_too_large() {
    let requests: Vec<_> = (0..9).map(|index| format!("GET http://a/{index}.\n###\n")).collect();
    let text = requests.concat();
    with(&text, async |editor| {
        let size = 8 * 1024 * 1024;
        let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {size}\r\n\r\n");
        let response = [head.into_bytes(), vec![0; size]].concat();
        for index in 0..9 {
            editor.run("http-send", &format!("/{index}.")).await;
            editor.receive(&response).await;
        }
        assert!(editor.block(0)[0].starts_with("This response was removed"));
        assert_eq!(editor.block(1)[1], "The body is not text");
        assert_eq!(editor.block(8)[1], "The body is not text");
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn an_unknown_document_changes_nothing() {
    with(TWO, async |editor| {
        let document = DocumentId(9);
        editor.tell(ToPlugin::Document(DocumentEvent::Closed { document }));
        editor.tell(ToPlugin::Document(DocumentEvent::Changed { document, edits: Vec::new() }));
        let (path, text) = ("/p/b.rest".into(), "GET http://a".into());
        let other = Document { id: document, path, text, is_saved: true };
        editor.tell(ToPlugin::Document(DocumentEvent::Shown { document: None, width: 60 }));
        editor.settle().await;
        assert_eq!(other.id, document);
        assert_eq!(editor.labels(), ["Send", "Send"]);
    })
    .await;
}

#[test]
fn the_manifest_has_the_commands_and_the_button() {
    let manifest = Manifest::read(include_str!("../../../plugin.toml")).unwrap();
    let keys: Vec<_> =
        manifest.commands.iter().map(|own| (&*own.name, own.keys.join(" "))).collect();
    let expected = [
        ("http-send", "C-c C-c"),
        ("http-stop", "C-c C-i"),
        ("http-fold", "C-c C-f"),
        ("http-response", "C-c C-o"),
        ("http-forget", ""),
    ];
    assert_eq!(keys, expected.map(|(name, keys)| (name, keys.to_owned())));
    let studio = Manifest::read(include_str!("../../../../studio/plugin.toml")).unwrap();
    for (own, other) in [
        ("http-send", "studio-run"),
        ("http-stop", "studio-interrupt"),
        ("http-fold", "studio-fold"),
        ("http-response", "studio-browse"),
    ] {
        let keys = |manifest: &Manifest, name: &str| {
            manifest.commands.iter().find(|own| own.name == name).unwrap().keys.clone()
        };
        assert_eq!(keys(&manifest, own), keys(&studio, other));
    }
    let [button] = &manifest.buttons[..] else { panic!("one button") };
    for line in ["GET http://a", "POST  {{host}}/a HTTP/1.1", "https://a", "DELETE localhost:80"] {
        assert!(button.line.matches(line), "{line}");
    }
    for line in ["", "GET", "Accept: a", "# GET a", "###", "  &a=1", "\"http://a\"", "GETS a"] {
        assert!(!button.line.matches(line), "{line}");
    }
}
