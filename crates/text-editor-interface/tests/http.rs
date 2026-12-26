#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

use std::time::Duration;

use proptest::prelude::*;
use text_editor_interface::http::{Limits, Reader, Request, Response, Url, send};
use text_editor_interface::{
    Call, Calls, ConnectionId, FromPlugin, Outcome, Problem, RequestId, Security, ServiceEvent,
    ToPlugin,
};
use tokio::join;
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

const LIMITS: Limits = Limits { time: Duration::from_secs(30), body: 1000 };
const HELLO: &str = "HTTP/1.1 200 OK\r\nContent-Length: 5\r\nX-Name: a\r\n\r\nhello";

fn request(method: &str, url: &str) -> Request {
    Request::new(method, Url::parse(url).unwrap())
}

fn written(request: &Request) -> String {
    String::from_utf8(request.write().unwrap()).unwrap()
}

/// Reads a response from parts of a size, with the end of the connection after it.
fn read(method: &str, text: &[u8], size: usize) -> Result<Response, String> {
    let mut reader = Reader::new(method, LIMITS.body);
    for part in text.chunks(size.max(1)) {
        if reader.read(part)? {
            break;
        }
    }
    reader.end()
}

/// The editor of a plugin, with the calls that it has received.
struct Editor {
    calls: Calls,
    messages: UnboundedReceiver<FromPlugin>,
}

impl Editor {
    fn new() -> Self {
        let (sender, messages) = unbounded_channel();
        Self { calls: Calls::new(sender), messages }
    }

    fn reply(&self, request: RequestId, result: Result<Outcome, Problem>) {
        assert_eq!(self.calls.receive(ToPlugin::Replied { request, result }), None);
    }

    fn tell(&self, event: ServiceEvent) {
        assert_eq!(self.calls.receive(ToPlugin::Service(event)), None);
    }
}

/// Returns the next call.
async fn next(messages: &mut UnboundedReceiver<FromPlugin>) -> (RequestId, Call) {
    match messages.recv().await {
        Some(FromPlugin::Call { request, call }) => (request, call),
        message => panic!("{message:?}"),
    }
}

/// Runs a request with a server that sends `parts` and then closes the connection. Returns the data
/// of the request too.
async fn exchange(
    request: &Request,
    parts: &[&str],
    reason: Option<&str>,
) -> (Result<Response, String>, Vec<u8>) {
    let mut editor = Editor::new();
    let mut messages = std::mem::replace(&mut editor.messages, unbounded_channel().1);
    let mut sent = Vec::new();
    let server = async {
        let (id, call) = next(&mut messages).await;
        let Call::Connect { connection, .. } = call else { panic!("{call:?}") };
        editor.reply(id, Ok(Outcome::Done));
        let length = request.write().unwrap().len();
        while sent.len() < length {
            let (id, call) = next(&mut messages).await;
            let Call::Send { connection: own, data } = call else { panic!("{call:?}") };
            assert_eq!(own, connection);
            sent.extend(data);
            editor.reply(id, Ok(Outcome::Done));
        }
        for part in parts {
            editor.tell(ServiceEvent::Received { connection, data: part.as_bytes().to_vec() });
        }
        let reason = reason.map(String::from);
        editor.tell(ServiceEvent::Disconnected { connection, reason });
        // The connection closes in each case.
        assert_eq!(next(&mut messages).await.1, Call::Disconnect { connection });
    };
    let (response, ()) = join!(send(&editor.calls, request, LIMITS), server);
    (response, sent)
}

#[test]
fn a_request_has_the_headers_that_a_server_needs() {
    let get = request("GET", "https://a.example:81/b%20c?d=%01#e");
    assert_eq!(
        written(&get),
        "GET /b%20c?d=%01 HTTP/1.1\r\nHost: a.example:81\r\nUser-Agent: text-editor\r\n\
         Accept: */*\r\nAccept-Encoding: identity\r\nConnection: close\r\n\r\n"
    );
    let post = request("POST", "http://[::1]/").header("user-agent", "own").body("\u{e9}");
    let text = written(&post);
    assert!(text.starts_with("POST / HTTP/1.1\r\nHost: [::1]\r\nAccept: "), "{text}");
    assert!(text.contains("\r\nContent-Length: 2\r\n"), "{text}");
    assert!(text.ends_with("\r\nuser-agent: own\r\n\r\n\u{e9}"), "{text}");
    assert!(written(&request("PUT", "http://a/")).contains("\r\nContent-Length: 0\r\n"));
}

#[test]
fn a_value_cannot_add_a_header() {
    let url = "http://a.example/";
    for wrong in [
        request("GET", url).header("X-A", "b\r\nX-C: d"),
        request("GET", url).header("X-A: b\r\nX-C", "d"),
        request("GET", url).header("", "d"),
        request("GET / HTTP/1.1\r\nX-A:", url),
    ] {
        assert!(wrong.write().is_err(), "{wrong:?}");
    }
    assert!(request("GET", url).header("X-A", "b\t\u{e9}").write().is_ok());
}

#[test]
fn no_debug_output_has_a_secret() {
    let request = request("GET", "http://a.example/?key=secret").header("X-Key", "secret");
    let text = format!("{:?}", request.body("secret"));
    assert!(text.contains("a.example") && text.contains("X-Key"), "{text}");
    assert!(!text.contains("secret"), "{text}");
    let response = read("GET", b"HTTP/1.1 200 OK\r\nSet-Cookie: secret\r\n\r\nsecret", 9).unwrap();
    assert!(!format!("{response:?}").contains("secret"), "{response:?}");
}

#[test]
fn a_response_ends_in_three_ways() {
    let chunked = "HTTP/1.1 200 OK\r\nTransfer-Encoding: Chunked\r\n\r\n\
                   3\r\nhel\r\n2;x=1\r\nlo\r\n0\r\n\r\n";
    let open = "HTTP/1.0 200\r\n\r\nhello";
    let early = format!("HTTP/1.1 103 Early Hints\r\nLink: b\r\n\r\n{HELLO}");
    for text in [HELLO, chunked, open, &early] {
        for size in 1..=text.len() {
            let response = read("GET", text.as_bytes(), size).unwrap();
            assert_eq!((response.code, &*response.body), (200, &b"hello"[..]), "{text} {size}");
        }
    }
    let response = read("GET", HELLO.as_bytes(), 7).unwrap();
    assert_eq!((response.reason.as_str(), response.header("x-NAME")), ("OK", Some("a")));
    let mut reader = Reader::new("GET", 1000);
    assert_eq!(reader.read(&HELLO.as_bytes()[..40]), Ok(false));
    assert_eq!(reader.response(), None);
    assert_eq!(reader.read(&HELLO.as_bytes()[40..HELLO.len() - 2]), Ok(false));
    assert_eq!(reader.response().map(|response| &*response.body), Some(&b"hel"[..]));
    for text in [HELLO, chunked] {
        for end in 0..text.len() - 5 {
            assert!(read("GET", &text.as_bytes()[..end], 9).is_err(), "{}", &text[..end]);
        }
    }
}

#[test]
fn some_responses_lack_a_body() {
    let length = "Content-Length: 5\r\n\r\n";
    for (method, start) in [("HEAD", "200 OK"), ("GET", "204 No Content"), ("GET", "304 Same")] {
        let text = format!("HTTP/1.1 {start}\r\n{length}");
        let mut reader = Reader::new(method, 1000);
        assert_eq!(reader.read(text.as_bytes()), Ok(true), "{text}");
        assert_eq!(reader.end().unwrap().body, b"");
    }
}

#[test]
fn a_damaged_or_large_response_is_an_error() {
    let long = "a".repeat(1001);
    let part = |text: &str| format!("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n{text}");
    for text in [
        "<html>".to_owned(),
        "HTTP/1.1 200 OK\r\nContent-Length: -5\r\n\r\n".into(),
        "HTTP/1.1 200 OK\r\nContent-Length: 1001\r\n\r\n".into(),
        format!("HTTP/1.1 200 OK\r\n\r\n{long}"),
        format!("HTTP/1.1 200 OK\r\nX-A: {}", "a".repeat(100_000)),
        part("xyz\r\n"),
        part("ffffffffffffff\r\n"),
        part("3e8\r\n"),
        part(&format!("3e9\r\n{long}\r\n0\r\n\r\n")),
        part(&format!("1;{}", "a".repeat(5000))),
    ] {
        assert!(read("GET", text.as_bytes(), 4096).is_err(), "{text:.90}");
    }
}

#[tokio::test]
async fn the_editor_connects_to_the_server_of_the_address() {
    let cases = [
        ("https://a.example/", "a.example", 443, Security::Tls { trusted: None }),
        ("http://127.0.0.1:81/b", "127.0.0.1", 81, Security::Plain),
        ("http://[::1]/", "::1", 80, Security::Plain),
    ];
    for (url, name, number, protection) in cases {
        let mut editor = Editor::new();
        let request = request("GET", url);
        let server = async {
            match next(&mut editor.messages).await {
                (id, Call::Connect { host, port, security, .. }) => {
                    assert_eq!((host.as_str(), port, security), (name, number, protection));
                    let result = Err(Problem::Failed("The server refused".into()));
                    editor.calls.receive(ToPlugin::Replied { request: id, result });
                }
                (_, call) => panic!("{call:?}"),
            }
        };
        let (response, ()) = join!(send(&editor.calls, &request, LIMITS), server);
        assert_eq!(response, Err("The server refused".into()));
        assert!(matches!(next(&mut editor.messages).await.1, Call::Disconnect { .. }));
    }
    let editor = Editor::new();
    assert!(send(&editor.calls, &request("GET", "ftp://a.example/"), LIMITS).await.is_err());
}

#[tokio::test]
async fn a_request_gets_its_response() {
    let get = request("GET", "http://a.example/");
    let (response, sent) = exchange(&get, &[&HELLO[..20], &HELLO[20..]], None).await;
    assert_eq!(response.unwrap().body, b"hello");
    assert_eq!(sent, get.write().unwrap());

    let large = request("POST", "http://a.example/").body(vec![b'a'; 2_000_000]);
    let (response, sent) = exchange(&large, &[HELLO], None).await;
    assert_eq!(
        (response.unwrap().body, sent.len()),
        (b"hello".to_vec(), large.write().unwrap().len())
    );

    // An error of the encryption after the last byte does no harm to a body without a length.
    let open = "HTTP/1.1 200 OK\r\n\r\nhello";
    let (response, _) = exchange(&get, &[open], Some("no end")).await;
    assert_eq!(response.unwrap().body, b"hello");
    let (response, _) = exchange(&get, &[&HELLO[..50]], Some("The network is down")).await;
    assert_eq!(response, Err("The network is down".into()));
}

#[tokio::test(start_paused = true)]
async fn a_silent_server_and_a_dropped_request_close_the_connection() {
    let mut editor = Editor::new();
    let get = request("GET", "http://a.example/");
    let response = send(&editor.calls, &get, LIMITS).await;
    assert_eq!(response, Err("The server did not respond".into()));
    let mut calls = Vec::new();
    while let Ok(FromPlugin::Call { call, .. }) = editor.messages.try_recv() {
        calls.push(call);
    }
    let [Call::Connect { connection, .. }, Call::Disconnect { connection: own }] = &*calls else {
        panic!("{calls:?}")
    };
    assert_eq!(connection, own);

    // Late data has no receiver, and the connections of the plugin itself stay its own.
    editor.tell(ServiceEvent::Received { connection: *own, data: b"late".to_vec() });
    let other = ServiceEvent::Received { connection: ConnectionId(1), data: b"own".to_vec() };
    let other = ToPlugin::Service(other);
    assert_eq!(editor.calls.receive(other.clone()), Some(other));
}

proptest! {
    #[test]
    fn no_response_is_a_panic(bytes: Vec<u8>, size in 1_usize..50) {
        let _ = read("GET", &bytes, size);
        for start in ["Transfer-Encoding: chunked\r\n\r\n", "\r\n", "Content-Length: 30\r\n\r\n"] {
            let text = [format!("HTTP/1.1 200 OK\r\n{start}").as_bytes(), &bytes].concat();
            let _ = read("GET", &text, size);
        }
    }

    #[test]
    fn the_parts_of_a_body_do_not_matter(parts: Vec<Vec<u8>>, size in 1_usize..50) {
        let body = parts.concat();
        let mut text = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n".to_vec();
        for part in parts.iter().filter(|part| !part.is_empty()) {
            text.extend(format!("{:x}\r\n", part.len()).bytes());
            text.extend(part);
            text.extend(b"\r\n");
        }
        text.extend(b"0\r\n\r\n");
        let response = read("GET", &text, size);
        if body.len() <= LIMITS.body {
            prop_assert_eq!(response.unwrap().body, body);
        } else {
            prop_assert!(response.is_err());
        }
    }
}
