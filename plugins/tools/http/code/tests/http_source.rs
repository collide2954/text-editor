//! Tests of the format of the requests in a file.

use std::time::Duration;

use proptest::prelude::*;
use wasm_plugin_http::source::{Part, Prompt, Request, Source};

/// Returns the only request in a text.
fn read(text: &str) -> Request {
    let mut requests = Source::read(text).requests;
    assert_eq!(requests.len(), 1, "{text}");
    requests.remove(0)
}

fn pairs(own: &[(String, String)]) -> Vec<(&str, &str)> {
    own.iter().map(|(name, value)| (name.as_str(), value.as_str())).collect()
}

fn text(text: &str) -> Part {
    Part::Text(text.into())
}

#[test]
fn a_request_has_a_method_an_address_headers_and_a_body() {
    let request = read(
        "\
POST https://example.com/items HTTP/1.1
Content-Type: application/json
# Accept: text/html
X-Time : 10:30

{
  \"a\": 1

}

",
    );
    assert_eq!((&*request.method, &*request.address), ("POST", "https://example.com/items"));
    let headers = [("Content-Type", "application/json"), ("X-Time", "10:30")];
    assert_eq!(pairs(&request.headers), headers);
    assert_eq!(request.body, [text("{\n  \"a\": 1\n\n}")]);
    assert_eq!((request.start, request.last, request.problem), (0, 8, None));
}

#[test]
fn the_method_can_be_missing_and_the_address_can_continue() {
    for line in ["https://example.com/a", "GET https://example.com/a", "get https://example.com/a"]
    {
        let request = read(line);
        assert_eq!((&*request.method, &*request.address), ("GET", "https://example.com/a"));
    }
    let request = read("DELETE {{host}}/a b\n  /c\n?d=1\n    &e=2 3\nAccept: */*");
    assert_eq!((&*request.method, &*request.address), ("DELETE", "{{host}}/a b/c?d=1&e=2 3"));
    assert_eq!((request.start, request.last), (0, 4));
    assert_eq!(read("GET").problem.unwrap(), "The address after GET is missing");
    let problem = read("WEBSOCKET ws://localhost").problem.unwrap();
    assert_eq!(problem, "The plugin cannot send WEBSOCKET requests");
}

#[test]
fn a_separator_ends_a_request() {
    let source = Source::read(
        "\
@host = localhost:8080

### Log in
# @name login
POST {{host}}/login

name=a
###

// A comment
// @name = me
GET {{host}}/me

### Nothing
### Last
{{host}}/last\r
Accept: a\r
",
    );
    let requests = &source.requests;
    let names: Vec<_> = requests.iter().map(|own| own.name.as_deref().unwrap()).collect();
    assert_eq!(names, ["login", "me", "Last"]);
    assert_eq!(requests[2].address, "{{host}}/last");
    assert_eq!(pairs(&requests[2].headers), [("Accept", "a")]);
    let lines: Vec<_> = requests.iter().map(|own| own.lines.clone()).collect();
    assert_eq!(lines, [2..7, 7..13, 14..18]);
    let at = [0, 2, 6, 7, 12, 13, 14, 17].map(|line| source.at(line));
    assert_eq!(at, [None, Some(0), Some(0), Some(1), Some(1), None, Some(2), Some(2)]);
    assert_eq!(source.named("me"), Some(1));
    assert_eq!(source.named("Log in"), None);
}

#[test]
fn the_last_definition_before_the_end_of_a_request_counts() {
    let source =
        Source::read("@a = 1\n@ b=x y \n###\n@a=2\nGET c\n###\nGET d\n###\n@a = 3\n@z = 9\n");
    let value = |name: &str, index: usize| source.value(name, &source.requests[index]);
    assert_eq!((value("a", 0), value("a", 1)), (Some("2"), Some("2")));
    assert_eq!((value("b", 0), value("z", 0), value("y", 0)), (Some("x y"), Some("9"), None));
}

#[test]
fn settings_are_in_comments() {
    let request = read(
        "\
# @name one
# @prompt user The name of the user
// @prompt token
# @timeout 5 m
# @no-redirect
# @note
GET a",
    );
    let prompt = |name: &str, description: &str| Prompt {
        name: name.into(),
        description: description.into(),
    };
    assert_eq!(request.prompts, [prompt("user", "The name of the user"), prompt("token", "")]);
    assert_eq!(request.timeout, Some(Duration::from_secs(300)));
    assert!(request.needs_yes && !request.has_script && request.problem.is_none());
    for (time, expected) in [("7", 7000), ("250ms", 250), ("250 ms", 250), ("2s", 2000)] {
        let request = read(&format!("# @timeout {time}\nGET a"));
        assert_eq!(request.timeout, Some(Duration::from_millis(expected)), "{time}");
    }
    for time in ["", "0", "x", "1 h", "99999999999999999999"] {
        assert!(read(&format!("# @timeout {time}\nGET a")).problem.is_some(), "{time}");
    }
}

#[test]
fn a_body_can_have_files() {
    let request = read("POST a\n\n--b\n< ./a b.png\n\n<@ c.json\n<p>\n<@utf-8 d\n");
    let file = |path: &str, has_variables| Part::File { path: path.into(), has_variables };
    let parts = [
        text("--b"),
        file("./a b.png", false),
        text(""),
        file("c.json", true),
        text("<p>"),
        file("d", true),
    ];
    assert_eq!(request.body, parts);
    assert_eq!(read("POST a\n\n\n< b").body, [file("b", false)]);
    let problem = read("POST a\n\n<@latin1 b.txt").problem.unwrap();
    assert_eq!(problem, "The plugin reads b.txt only as UTF-8, not as latin1");
}

#[test]
fn scripts_are_not_a_part_of_the_body() {
    let source = Source::read(
        "\
< {%
  request.variables.set(\"a\", 1)
%}
POST a

{}
> {% client.global.set(\"b\", 2); %}

<> old.200.json
>>! new.json
###
< first.js
GET b

> {%
  client.log(3)
%}
> last.js
###
POST c

> quoted
",
    );
    let bodies: Vec<_> = source.requests.iter().map(|own| own.body.clone()).collect();
    assert_eq!(bodies, [vec![text("{}")], vec![], vec![text("> quoted")]]);
    let scripts: Vec<_> = source.requests.iter().map(|own| own.has_script).collect();
    assert_eq!(scripts, [true, true, false]);
    assert_eq!(source.requests[1].last, 17);
}

#[test]
fn a_line_that_is_not_a_header_is_named() {
    let problem = read("GET http://a\nGET http://b").problem.unwrap();
    assert!(problem.starts_with("Line 2 is not a header"), "{problem}");
    assert!(read("POST a\n{ \"b\": 1 }").problem.is_some());
}

proptest! {
    #[test]
    fn each_text_has_requests_in_order(
        lines in prop::collection::vec("(###|@a = |GET |< |> \\{%|%\\}|# @|\\{\\{)?[a-z:?\r é]{0,6}", 0..20),
    ) {
        let text = lines.join("\n");
        let source = Source::read(&text);
        let count = text.split('\n').count();
        let mut end = 0;
        for request in &source.requests {
            prop_assert!(request.lines.start >= end && request.lines.end <= count);
            prop_assert!(request.lines.contains(&request.start) && request.lines.contains(&request.last));
            prop_assert!(request.start <= request.last);
            end = request.lines.end;
        }
    }
}
