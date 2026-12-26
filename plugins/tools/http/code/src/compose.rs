//! The request for the server, with the values of its variables.

use base64::Engine as _;
use base64::prelude::BASE64_STANDARD;
use text_editor_interface::http::{Request as Message, Url};

use crate::masks::Masks;
use crate::source::{Part, Request};
use crate::variables::Scope;

/// The ports for which an address without a scheme uses TLS.
const TLS_PORTS: [&str; 2] = [":443", ":8443"];

/// A file in the body of a request with its content.
pub type Attached = (String, Vec<u8>);

/// Returns the texts of a request that can contain variables. `files` has the files of its body.
pub fn texts<'a>(request: &'a Request, files: &'a [Attached]) -> Vec<&'a str> {
    let mut texts = vec![request.address.as_str()];
    for (name, value) in &request.headers {
        texts.extend([name.as_str(), value]);
    }
    for part in &request.body {
        match part {
            Part::Text(text) => texts.push(text),
            Part::File { path, has_variables } => {
                texts.push(path);
                texts.extend(attached(files, path).filter(|_| *has_variables).and_then(as_text));
            }
        }
    }
    texts
}

fn attached<'a>(files: &'a [Attached], path: &str) -> Option<&'a [u8]> {
    files.iter().find(|(own, _)| own == path).map(|(_, content)| content.as_slice())
}

fn as_text(content: &[u8]) -> Option<&str> {
    std::str::from_utf8(content).ok()
}

/// Returns a string that stays the same until the request or a variable in it changes.
pub fn outline(request: &Request, scope: &Scope<'_>) -> String {
    let mut outline = format!("{} {}\n", request.method, scope.outline(&request.address));
    for (name, value) in &request.headers {
        outline.extend([&scope.outline(name), ":", &scope.outline(value), "\n"]);
    }
    for part in &request.body {
        match part {
            Part::Text(text) => outline.extend(["\n", &scope.outline(text)]),
            Part::File { path, has_variables } => {
                outline
                    .extend([if *has_variables { "\n<@ " } else { "\n< " }, &scope.outline(path)]);
            }
        }
    }
    outline
}

/// Returns the address of a request.
pub fn address(request: &Request, scope: &Scope<'_>) -> Result<Url, String> {
    let text = scope.fill(&request.address)?;
    let text = if text.starts_with('/') {
        let host = request.headers.iter().find(|(name, _)| name.eq_ignore_ascii_case("host"));
        let (_, host) = host.ok_or("An address without a server needs the header Host")?;
        let host = scope.fill(host)?;
        let is_tls = TLS_PORTS.iter().any(|port| host.ends_with(port));
        format!("{}://{host}{text}", if is_tls { "https" } else { "http" })
    } else if text.split_once("://").is_some_and(|(scheme, _)| is_scheme(scheme)) {
        text
    } else {
        format!("http://{text}")
    };
    // The error does not contain the address, which can have a secret.
    let url = Url::parse(&text).map_err(|error| format!("The address is not valid: {error}"))?;
    match url.scheme() {
        "http" | "https" => Ok(url),
        _ => Err("The address does not start with http:// or https://".into()),
    }
}

fn is_scheme(text: &str) -> bool {
    text.chars().all(|letter| letter.is_ascii_alphanumeric() || "+-.".contains(letter))
}

/// Returns the method and the address with a mask in place of each secret. A mask is not valid in each
/// part of an address, and then the text is the one in the file.
pub fn title(request: &Request, scope: &Scope<'_>) -> String {
    let url = scope.masked(|scope| address(request, scope)).ok().and_then(|mut url| {
        url.set_username("").ok()?;
        url.set_password(None).ok()?;
        Some(url.to_string())
    });
    format!("{} {}", request.method, url.as_deref().unwrap_or(&request.address))
}

/// Returns the request for the server. `masks` gets the forms of its secrets.
pub fn compose(
    request: &Request,
    scope: &Scope<'_>,
    files: &[Attached],
    masks: &mut Masks,
) -> Result<Message, String> {
    let mut url = address(request, scope)?;
    let mut headers = Vec::new();
    for (name, value) in &request.headers {
        // The length is the one of the body with the values of the variables.
        if !name.eq_ignore_ascii_case("content-length") {
            headers.push((scope.fill(name)?, scope.fill(value)?));
        }
    }
    let header = |name: &str| headers.iter().position(|(own, _)| own.eq_ignore_ascii_case(name));
    if let Some(index) = header("authorization") {
        if let Some((user, password)) = basic(&headers[index].1) {
            headers[index].1 = credentials(user, password, masks);
        }
    } else if !url.username().is_empty() || url.password().is_some() {
        let [user, password] = [url.username(), url.password().unwrap_or_default()].map(decode);
        headers.push(("Authorization".into(), credentials(&user, &password, masks)));
    }
    let _ = url.set_username("").and_then(|()| url.set_password(None));
    let kind = headers.iter().find(|(name, _)| name.eq_ignore_ascii_case("content-type"));
    let kind = kind.map_or_default(|(_, value)| value.to_ascii_lowercase());
    let mut body = Vec::new();
    let line_break = if kind.starts_with("multipart/") { "\r\n" } else { "\n" };
    let is_form = kind.starts_with("application/x-www-form-urlencoded");
    for (index, part) in request.body.iter().enumerate() {
        if index > 0 && !is_form {
            body.extend_from_slice(line_break.as_bytes());
        }
        match part {
            Part::Text(text) => {
                let text = scope.fill(text)?;
                if is_form {
                    text.lines().for_each(|line| body.extend_from_slice(line.trim().as_bytes()));
                } else if line_break == "\n" {
                    body.extend_from_slice(text.as_bytes());
                } else {
                    body.extend_from_slice(text.replace('\n', line_break).as_bytes());
                }
            }
            Part::File { path, has_variables } => {
                let content = attached(files, path);
                let content = content.ok_or_else(|| format!("{path} was not read"))?;
                if *has_variables {
                    let text = as_text(content).ok_or_else(|| format!("{path} is not UTF-8"))?;
                    body.extend_from_slice(scope.fill(text)?.as_bytes());
                } else {
                    body.extend_from_slice(content);
                }
            }
        }
    }
    // Each part of a form with several parts ends with a line break, also the last one.
    if line_break == "\r\n" && !body.is_empty() {
        body.extend_from_slice(line_break.as_bytes());
    }
    scope.received().iter().for_each(|secret| masks.add(secret));
    Ok(Message { method: request.method.clone(), url, headers, body })
}

/// Returns the user and the password in a header such as `Basic user:password`. The header can also
/// have the form for the server already.
fn basic(value: &str) -> Option<(&str, &str)> {
    let (scheme, rest) = value.split_once(char::is_whitespace)?;
    let rest = rest.trim();
    let pair = rest.split_once(':').or_else(|| rest.split_once(char::is_whitespace));
    let (user, password) = pair.filter(|_| scheme.eq_ignore_ascii_case("basic"))?;
    Some((user.trim(), password.trim()))
}

/// Returns the header for a user with a password, which is a secret too.
fn credentials(user: &str, password: &str, masks: &mut Masks) -> String {
    let pair = BASE64_STANDARD.encode(format!("{user}:{password}"));
    masks.add(&pair);
    format!("Basic {pair}")
}

/// Returns the text of a part of an address, such as `a b` for `a%20b`.
fn decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while let Some(&byte) = bytes.get(at) {
        let code = bytes.get(at + 1..at + 3).filter(|_| byte == b'%');
        let code = code.and_then(|code| std::str::from_utf8(code).ok());
        let code = code.and_then(|code| u8::from_str_radix(code, 16).ok());
        decoded.push(code.unwrap_or(byte));
        at += if code.is_some() { 3 } else { 1 };
    }
    String::from_utf8_lossy(&decoded).into_owned()
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::source::Source;

    fn compose_with(
        text: &str,
        values: &[(&str, &str)],
        files: &[(&str, &[u8])],
    ) -> (Result<Message, String>, Masks) {
        let source = Source::read(text);
        let responses = BTreeMap::new();
        let mut scope = Scope::new(&source, &source.requests[0], &responses);
        for (name, value) in values {
            scope.enter((*name).into(), (*value).into());
        }
        let files: Vec<_> =
            files.iter().map(|(path, content)| ((*path).to_owned(), content.to_vec())).collect();
        let mut masks = Masks::default();
        (compose(&source.requests[0], &scope, &files, &mut masks), masks)
    }

    fn sent(text: &str) -> Message {
        compose_with(text, &[], &[]).0.unwrap()
    }

    fn body(text: &str) -> String {
        String::from_utf8(sent(text).body).unwrap()
    }

    #[test]
    fn an_address_can_lack_its_scheme_or_its_server() {
        let address = |text: &str| compose_with(text, &[], &[]).0.map(|own| own.url.to_string());
        for (text, expected) in [
            ("GET example.com/a b?c=é", "http://example.com/a%20b?c=%C3%A9"),
            ("localhost:8080", "http://localhost:8080/"),
            ("https://example.com/#top", "https://example.com/#top"),
            ("example.com/?to=https://a.b", "http://example.com/?to=https://a.b"),
            ("GET /a?b\nHost: example.com:8080", "http://example.com:8080/a?b"),
            ("GET /a\nhost: example.com:8443", "https://example.com:8443/a"),
        ] {
            assert_eq!(address(text), Ok(expected.into()), "{text}");
        }
        for text in ["GET /a", "ftp://example.com", "http://", "http://a b/", "http://[::1"] {
            assert!(address(text).is_err(), "{text}");
        }
    }

    #[test]
    fn a_title_does_not_have_the_secrets_of_the_address() {
        for (text, expected) in [
            ("GET http://a/{{id}} b?key={{key}}&c", "GET http://a/5%20b?key=***&c"),
            ("GET http://me:{{password}}@a/", "GET http://a/"),
            ("GET http://{{key}}.example.com", "GET http://***.example.com/"),
            ("GET http://a:{{pin}}/b", "GET http://a:{{pin}}/b"),
        ] {
            let source = Source::read(text);
            let responses = BTreeMap::new();
            let mut scope = Scope::new(&source, &source.requests[0], &responses);
            for (name, value) in [("id", "5"), ("key", "a b#c/&"), ("password", "x"), ("pin", "80")]
            {
                scope.enter(name.into(), value.into());
            }
            assert_eq!(title(&source.requests[0], &scope), expected);
        }
    }

    #[test]
    fn the_length_of_the_body_is_not_the_one_in_the_file() {
        let message =
            sent("POST a\nContent-Length: 99\nHost: b\nX: {{v}}\n@v = 1\n\nabc\n###\n@v = 2");
        assert_eq!(message.headers, [("Host".into(), "b".into()), ("X".into(), "2".into())]);
        assert_eq!(message.body, b"abc");
    }

    #[test]
    fn a_form_is_one_line_and_a_part_of_a_form_ends_with_both_signs() {
        let form = "Content-Type: application/x-www-form-urlencoded; charset=utf-8";
        assert_eq!(body(&format!("POST a\n{form}\n\na=1\n&b=2 &\n  c=3\n")), "a=1&b=2 &c=3");
        let text =
            "POST a\ncontent-type: multipart/form-data; boundary=b\n\n--b\nX: 1\n\ny\n--b--\n";
        assert_eq!(body(text), "--b\r\nX: 1\r\n\r\ny\r\n--b--\r\n");
        assert_eq!(body("POST a\n\n1\n2\n"), "1\n2");
    }

    #[test]
    fn a_file_has_variables_only_with_its_sign() {
        let text = "POST a\n\n[\n< a.bin\n<@ b.txt\n]";
        let files = [("a.bin", &b"\xff{{v}}"[..]), ("b.txt", b"{{v}}")];
        let message = compose_with(text, &[("v", "1")], &files).0.unwrap();
        assert_eq!(message.body, b"[\n\xff{{v}}\n1\n]");
        let wrong = compose_with(text, &[("v", "1")], &[("a.bin", b""), ("b.txt", b"\xff")]).0;
        assert_eq!(wrong, Err("b.txt is not UTF-8".into()));
    }

    #[test]
    fn a_user_with_a_password_becomes_a_header() {
        // This is `Basic user:pass word`.
        let coded = "Basic dXNlcjpwYXNzIHdvcmQ=";
        for text in [
            "GET a\nAuthorization: Basic user:{{password}}",
            "GET a\nAuthorization: basic user {{password}}",
            "http://user:{{password}}@a/",
        ] {
            let (message, masks) = compose_with(text, &[("password", "pass word")], &[]);
            let message = message.unwrap();
            assert_eq!(message.headers, [("Authorization".into(), coded.into())], "{text}");
            assert_eq!(message.url.as_str(), "http://a/");
            assert_eq!(masks.hide(coded), "Basic ***");
        }
        for value in [coded, "Bearer a:b"] {
            let message = sent(&format!("GET a\nAuthorization: {value}"));
            assert_eq!(message.headers, [("Authorization".into(), value.into())]);
        }
    }
}
