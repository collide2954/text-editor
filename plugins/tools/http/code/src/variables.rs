//! The variables of a request, such as `{{host}}`.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::rc::Rc;
use std::time::{SystemTime, UNIX_EPOCH};

use text_editor_interface::http::Response;
use uuid::Uuid;

use crate::json;
use crate::masks::MASK;
use crate::source::{Request, Source};

/// Maximum number of bytes of a string with the values of its variables.
const LONGEST: usize = 8 * 1024 * 1024;
/// Maximum number of bytes of a value in [`Scope::outline`].
const LONGEST_OUTLINE: usize = 64 * 1024;
/// Maximum number of variables whose values contain each other.
const DEEPEST: usize = 32;
/// The parts of a name that make its value a secret.
const SECRET_PARTS: [&str; 7] =
    ["password", "passwd", "passphrase", "secret", "token", "credential", "apikey"];
/// The whole words of a name that make its value a secret.
const SECRET_WORDS: [&str; 6] = ["pass", "pwd", "pin", "key", "auth", "jwt"];

/// A part of a string with variables.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Piece<'a> {
    Text(&'a str),
    Variable {
        name: &'a str,
        /// Whether the value gets the form for a part of an address, as in `{{%name}}`.
        is_encoded: bool,
        /// The text with the brackets.
        source: &'a str,
    },
}

/// Returns the parts of a string. Brackets around something else than a name are text.
pub fn pieces(text: &str) -> Vec<Piece<'_>> {
    let mut pieces = Vec::new();
    let (mut start, mut from) = (0, 0);
    while let Some(open) = text[from..].find("{{").map(|at| from + at) {
        let Some(close) = text[open..].find("}}").map(|at| open + at) else { break };
        let inner = text[open + 2..close].trim();
        let (is_encoded, name) = match inner.strip_prefix('%') {
            Some(name) => (true, name.trim_start()),
            None => (false, inner),
        };
        if !is_name(name) {
            from = open + 1;
            continue;
        }
        if start < open {
            pieces.push(Piece::Text(&text[start..open]));
        }
        from = close + 2;
        pieces.push(Piece::Variable { name, is_encoded, source: &text[open..from] });
        start = from;
    }
    if start < text.len() {
        pieces.push(Piece::Text(&text[start..]));
    }
    pieces
}

fn is_name(text: &str) -> bool {
    let is_plain = text.chars().all(|letter| letter.is_alphanumeric() || "_-.".contains(letter));
    let is_special = text.starts_with('$') || reference(text).is_some();
    !text.is_empty() && !text.contains('\n') && (is_plain || is_special)
}

/// Splits a name such as `login.response.body.$.token` after the name of the request.
fn reference(name: &str) -> Option<(&str, &str)> {
    name.split_once(".response.").filter(|(request, _)| !request.is_empty())
}

/// Whether the value of a variable is a secret, by its name.
pub fn is_secret(name: &str) -> bool {
    let lower = name.to_lowercase();
    if SECRET_PARTS.iter().any(|part| lower.contains(part)) {
        return true;
    }
    let mut words = String::new();
    let mut was_small = false;
    for letter in name.chars() {
        if letter.is_uppercase() && was_small || !letter.is_alphanumeric() {
            words.push(' ');
        }
        was_small = letter.is_lowercase() || letter.is_numeric();
        words.extend(letter.to_lowercase());
    }
    words.split(|letter: char| !letter.is_alphanumeric()).any(|word| SECRET_WORDS.contains(&word))
}

/// The meaning of a name in a request.
enum Meaning<'a> {
    /// A value that is new each time, such as `$timestamp`.
    Dynamic,
    /// The text of a definition in the file.
    Defined(&'a str),
    /// A part of an earlier response.
    Response(&'a str, &'a str),
    /// A value that the user enters.
    Entered,
}

/// The values of the variables of one request.
#[derive(Debug)]
pub struct Scope<'a> {
    source: &'a Source,
    request: &'a Request,
    /// The responses by the names of their requests.
    responses: &'a BTreeMap<String, Rc<Response>>,
    /// The values that the user has entered.
    entered: BTreeMap<String, String>,
    /// The values of the definitions, which are the same everywhere in the request.
    filled: RefCell<BTreeMap<String, String>>,
    /// The definitions that contain the current text.
    inside: RefCell<Vec<String>>,
    /// The secrets in the values from other responses.
    received: RefCell<Vec<String>>,
    /// Whether each secret has the value [`MASK`].
    is_masked: Cell<bool>,
}

impl<'a> Scope<'a> {
    pub fn new(
        source: &'a Source,
        request: &'a Request,
        responses: &'a BTreeMap<String, Rc<Response>>,
    ) -> Self {
        Self {
            source,
            request,
            responses,
            entered: BTreeMap::new(),
            filled: RefCell::default(),
            inside: RefCell::default(),
            received: RefCell::default(),
            is_masked: Cell::new(false),
        }
    }

    /// Runs the work with a mask in place of each secret, for a visible string.
    pub fn masked<T>(&self, work: impl FnOnce(&Self) -> T) -> T {
        self.filled.take();
        self.is_masked.set(true);
        let result = work(self);
        self.is_masked.set(false);
        self.filled.take();
        result
    }

    pub fn enter(&mut self, name: String, value: String) {
        self.entered.insert(name, value);
        self.filled.take();
    }

    /// Returns the secrets from other responses that a filled string has contained.
    pub fn received(&self) -> Vec<String> {
        self.received.borrow().clone()
    }

    fn meaning<'b>(&'b self, name: &'b str) -> Meaning<'b> {
        if name.starts_with('$') {
            return Meaning::Dynamic;
        }
        // `@prompt` takes precedence over the value in the file.
        if !self.request.prompts.iter().any(|prompt| prompt.name == name) {
            let value = self.source.value(name, self.request).filter(|value| !value.is_empty());
            if let Some(value) = value {
                return Meaning::Defined(value);
            }
            if let Some((request, part)) = reference(name) {
                return Meaning::Response(request, part);
            }
        }
        Meaning::Entered
    }

    /// Runs the work for the text of a definition, unless this text contains itself.
    fn within<T>(&self, name: &str, work: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
        let is_known = self.inside.borrow().iter().any(|own| own == name);
        if is_known || self.inside.borrow().len() == DEEPEST {
            return Err(format!(
                "The value of {name} contains itself, or too many other variables"
            ));
        }
        self.inside.borrow_mut().push(name.to_owned());
        let result = work();
        self.inside.borrow_mut().pop();
        result
    }

    /// Returns the names in some texts whose values the user still has to enter.
    pub fn missing<'b>(&self, texts: impl Iterator<Item = &'b str>) -> Result<Vec<String>, String> {
        let (mut names, mut seen) = (Vec::new(), BTreeSet::new());
        for text in texts {
            self.collect(text, &mut names, &mut seen)?;
        }
        Ok(names)
    }

    fn collect(
        &self,
        text: &str,
        names: &mut Vec<String>,
        seen: &mut BTreeSet<String>,
    ) -> Result<(), String> {
        for piece in pieces(text) {
            let Piece::Variable { name, .. } = piece else { continue };
            match self.meaning(name) {
                Meaning::Defined(value) => self.within(name, || {
                    if seen.insert(name.to_owned()) {
                        self.collect(value, names, seen)
                    } else {
                        Ok(())
                    }
                })?,
                Meaning::Entered if self.entered.contains_key(name) => {}
                Meaning::Entered if seen.insert(name.to_owned()) => names.push(name.to_owned()),
                _ => {}
            }
        }
        Ok(())
    }

    /// Returns a string with the values of its variables.
    pub fn fill(&self, text: &str) -> Result<String, String> {
        let mut filled = String::new();
        for piece in pieces(text) {
            match piece {
                Piece::Text(text) => filled.push_str(text),
                Piece::Variable { name, is_encoded, .. } => {
                    let value = self.value(name)?;
                    filled.push_str(&if is_encoded { encode(&value) } else { value });
                }
            }
            if filled.len() > LONGEST {
                return Err("The values of the variables are too long".into());
            }
        }
        Ok(filled)
    }

    fn value(&self, name: &str) -> Result<String, String> {
        match self.meaning(name) {
            Meaning::Defined(text) => {
                if let Some(value) = self.filled.borrow().get(name) {
                    return Ok(value.clone());
                }
                let value = self.within(name, || self.fill(text))?;
                self.filled.borrow_mut().insert(name.to_owned(), value.clone());
                Ok(value)
            }
            Meaning::Dynamic => dynamic(name),
            Meaning::Response(request, part) => self.receive(request, part),
            Meaning::Entered if self.is_masked.get() && is_secret(name) => Ok(MASK.into()),
            Meaning::Entered => {
                let value = self.entered.get(name).cloned();
                value.ok_or_else(|| format!("The value of {name} is missing"))
            }
        }
    }

    /// Returns a string with the values from the file. The other variables stay, so a different result
    /// means that the request has changed.
    pub fn outline(&self, text: &str) -> String {
        self.outline_with(text, &mut BTreeMap::new())
    }

    fn outline_with(&self, text: &str, known: &mut BTreeMap<String, String>) -> String {
        let mut outline = String::new();
        for piece in pieces(text) {
            let (Piece::Text(source) | Piece::Variable { source, .. }) = piece;
            let Piece::Variable { name, .. } = piece else {
                outline.push_str(source);
                continue;
            };
            if !known.contains_key(name) {
                let value = match self.meaning(name) {
                    Meaning::Defined(text) => {
                        self.within(name, || Ok(self.outline_with(text, known))).ok()
                    }
                    _ => None,
                };
                let value = value.filter(|value| value.len() <= LONGEST_OUTLINE);
                known.insert(name.to_owned(), value.unwrap_or_else(|| source.to_owned()));
            }
            outline.push_str(known.get(name).map_or(source, String::as_str));
        }
        outline
    }

    /// Returns a part of an earlier response, such as `body.$.token` or `headers.ETag`.
    fn receive(&self, name: &str, part: &str) -> Result<String, String> {
        if self.source.named(name).is_none() {
            return Err(format!("No request has the name {name}"));
        }
        let response = self.responses.get(name);
        let response = response.ok_or_else(|| format!("Send {name} first"))?;
        let (kind, path) = part.split_once('.').unwrap_or((part, ""));
        let value = match kind {
            "headers" => response.header(path).map(str::to_owned),
            "body" if matches!(path, "" | "*") => String::from_utf8(response.body.clone()).ok(),
            "body" => json::find(&response.body, path)?,
            _ => return Err(format!("{name}.response.{part} is not a part of a response")),
        };
        let value = value.ok_or_else(|| format!("The response to {name} does not have {path}"))?;
        if is_secret(path) {
            if self.is_masked.get() {
                return Ok(MASK.into());
            }
            self.received.borrow_mut().push(value.clone());
        }
        Ok(value)
    }
}

/// Returns a value for a name such as `$timestamp`.
fn dynamic(name: &str) -> Result<String, String> {
    let mut words = name.split_whitespace();
    let kind = words.next().unwrap_or_default();
    let words: Vec<_> = words.collect();
    let value = match (kind, &*words) {
        ("$guid" | "$uuid" | "$random.uuid", []) => Some(Uuid::new_v4().to_string()),
        ("$timestamp", []) => {
            let time = SystemTime::now().duration_since(UNIX_EPOCH);
            Some(time.map_or(0, |time| time.as_secs()).to_string())
        }
        ("$randomInt", []) => Some(random(0, 1000).to_string()),
        ("$randomInt", [first, end]) => {
            let range = first.parse().ok().zip(end.parse().ok());
            range
                .filter(|(first, end)| first < end)
                .map(|(first, end)| random(first, end).to_string())
        }
        _ => None,
    };
    value.ok_or_else(|| format!("The plugin does not have the variable {name}"))
}

/// Returns a random number from `first` to `end`, without `end`.
fn random(first: i64, end: i64) -> i64 {
    let count = i128::from(end) - i128::from(first);
    let random = Uuid::new_v4().as_u64_pair().1 & (u64::MAX >> 2);
    i64::try_from(i128::from(first) + i128::from(random) % count).unwrap_or(first)
}

/// Returns a string in the form for a part of an address, such as `a%20b`.
pub fn encode(text: &str) -> String {
    let mut encoded = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) {
            encoded.push(byte.into());
        } else {
            let _ = write!(encoded, "%{byte:02X}");
        }
    }
    encoded
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    /// Runs a test with the first request of a text, and with a response to `login`.
    fn with(requests: &str, test: impl FnOnce(&mut Scope<'_>)) {
        let source = Source::read(requests);
        let response = Response {
            code: 200,
            headers: vec![("ETag".into(), "7".into())],
            body: br#"{"token": "abc", "id": 5}"#.into(),
            ..Response::default()
        };
        let responses = BTreeMap::from([("login".to_owned(), Rc::new(response))]);
        test(&mut Scope::new(&source, &source.requests[0], &responses));
    }

    #[test]
    fn only_a_name_in_brackets_is_a_variable() {
        let names = |text| {
            let names = pieces(text).into_iter().filter_map(|piece| match piece {
                Piece::Variable { name, is_encoded, .. } => Some((name, is_encoded)),
                Piece::Text(_) => None,
            });
            names.collect::<Vec<_>>()
        };
        assert_eq!(
            names("a{{b}}{{ c-d }}/{{%e.f}}"),
            [("b", false), ("c-d", false), ("e.f", true)]
        );
        assert_eq!(names("{{$randomInt 1 5}}"), [("$randomInt 1 5", false)]);
        let path = "{{a.response.body.$['b c']}}";
        assert_eq!(names(path), [("a.response.body.$['b c']", false)]);
        assert_eq!(names("{{{a}}}"), [("a", false)]);
        for text in ["{{}}", "{{a", "{a}", "{{a b}}", "{{a\nb}}", "{{\"a\": 1}}", "}}{{"] {
            assert_eq!(names(text), [], "{text}");
        }
    }

    #[test]
    fn a_name_says_whether_its_value_is_a_secret() {
        for name in [
            "password",
            "Password",
            "dbPassword",
            "TOKEN",
            "accesstoken",
            "api_key",
            "apiKey",
            "API-KEY",
            "client.secret",
            "pass",
            "userPass",
            "KEY",
        ] {
            assert!(is_secret(name), "{name}");
        }
        for name in ["host", "user", "monkey", "compass", "keyboard", "author", "id", "spin", ""] {
            assert!(!is_secret(name), "{name}");
        }
    }

    #[test]
    fn a_value_can_have_other_variables() {
        let text =
            "@host = {{name}}.com\n@name = a\n@empty =\nGET {{host}}\n###\n# @name login\nGET b";
        with(text, |scope| {
            let missing = |text: &str, scope: &Scope<'_>| scope.missing([text].into_iter());
            assert_eq!(scope.fill("http://{{host}}/{{ name }}"), Ok("http://a.com/a".into()));
            let names = missing("{{host}} {{user}} {{empty}} {{user}} {{$uuid}}", scope);
            assert_eq!(names, Ok(vec!["user".into(), "empty".into()]));
            assert_eq!(scope.fill("{{user}}"), Err("The value of user is missing".into()));
            scope.enter("user".into(), "A & é {{name}}".into());
            assert_eq!(scope.fill("{{user}}"), Ok("A & é {{name}}".into()));
            assert_eq!(scope.fill("{{%user}}"), Ok("A%20%26%20%C3%A9%20%7B%7Bname%7D%7D".into()));
            assert_eq!(missing("{{user}} {{empty}}", scope), Ok(vec!["empty".into()]));
            assert_eq!(scope.outline("{{host}} {{user}} {{$uuid}}"), "a.com {{user}} {{$uuid}}");
        });
    }

    #[test]
    fn a_prompt_takes_precedence_over_a_definition() {
        with("@id = 5\n# @prompt id\nGET {{id}}", |scope| {
            assert_eq!(scope.missing(["{{id}}"].into_iter()), Ok(vec!["id".into()]));
        });
    }

    #[test]
    fn values_that_contain_each_other_end() {
        let circle = "@a = {{b}}{{b}}\n@b = {{c}}{{c}}\n@c = {{a}}{{a}}\nGET {{a}}";
        with(circle, |scope| {
            let problem = "The value of a contains itself, or too many other variables";
            assert_eq!(scope.fill("{{a}}"), Err(problem.into()));
            assert_eq!(scope.missing(["{{a}}"].into_iter()), Err(problem.into()));
            assert!(scope.outline("{{a}}").contains("{{a}}"));
        });
        let mut doubled = String::from("@a0 = x\n");
        for index in 1..32 {
            let last = index - 1;
            let _ = writeln!(doubled, "@a{index} = {{{{a{last}}}}}{{{{a{last}}}}}");
        }
        with(&(doubled + "GET a"), |scope| {
            assert_eq!(scope.missing(["{{a31}}"].into_iter()), Ok(Vec::new()));
            assert_eq!(
                scope.fill("{{a31}}"),
                Err("The values of the variables are too long".into())
            );
            assert!(scope.outline("{{a31}}").len() <= 1 << 31);
            assert_eq!(scope.outline("{{a3}}"), "xxxxxxxx");
        });
    }

    #[test]
    fn a_response_has_values() {
        with("GET a\n###\n# @name login\nGET b\n###\n# @name other\nGET c", |scope| {
            assert_eq!(scope.missing(["{{login.response.body.$.id}}"].into_iter()), Ok(Vec::new()));
            assert_eq!(scope.fill("{{login.response.body.$.id}}"), Ok("5".into()));
            assert_eq!(scope.fill("{{login.response.headers.etag}}"), Ok("7".into()));
            let body = scope.fill("{{login.response.body.*}}").unwrap();
            assert_eq!(body, r#"{"token": "abc", "id": 5}"#);
            assert_eq!(scope.received(), [""; 0]);
            assert_eq!(scope.fill("{{login.response.body.$.token}}"), Ok("abc".into()));
            assert_eq!(scope.received(), ["abc"]);
            scope.enter("pin".into(), "12".into());
            let text = "{{pin}} {{login.response.body.$.id}} {{login.response.body.$.token}}";
            assert_eq!(scope.masked(|scope| scope.fill(text)), Ok("*** 5 ***".into()));
            assert_eq!(scope.fill(text), Ok("12 5 abc".into()));
            for (name, problem) in [
                ("other.response.body.$.a", "Send other first"),
                ("none.response.body.$.a", "No request has the name none"),
                ("login.response.body.$.a", "The response to login does not have $.a"),
                ("login.response.headers.a", "The response to login does not have a"),
                ("login.response.status", "login.response.status is not a part of a response"),
            ] {
                assert_eq!(scope.fill(&format!("{{{{{name}}}}}")), Err(problem.into()));
            }
        });
    }

    #[test]
    fn some_values_are_new_each_time() {
        assert_ne!(dynamic("$uuid"), dynamic("$uuid"));
        assert_eq!(dynamic("$guid").unwrap().len(), 36);
        assert!(dynamic("$timestamp").unwrap().parse::<u64>().unwrap() > 1_700_000_000);
        assert_eq!(dynamic("$randomInt -3 -2"), Ok("-3".into()));
        for _ in 0..100 {
            let random: i64 = dynamic("$randomInt 5 8").unwrap().parse().unwrap();
            assert!((5..8).contains(&random));
        }
        let all = format!("$randomInt {} {}", i64::MIN, i64::MAX);
        assert!(dynamic(&all).is_ok());
        for name in ["$randomInt 5 5", "$randomInt a b", "$processEnv HOME", "$"] {
            let problem = format!("The plugin does not have the variable {name}");
            assert_eq!(dynamic(name), Err(problem));
        }
    }

    proptest! {
        #[test]
        fn the_pieces_are_the_whole_text(text in "(\\{\\{|\\}\\}|[a%$ .é\n]){0,20}") {
            let joined: String = pieces(&text).into_iter().map(|piece| match piece {
                Piece::Text(text) | Piece::Variable { source: text, .. } => text,
            }).collect();
            prop_assert_eq!(joined, text);
        }
    }
}
