//! The requests in the text of a file. This module only parses text.
//!
//! The format is the common part of the REST Client of Visual Studio Code and of the HTTP Client of
//! `JetBrains`. A line that starts with `###` separates two requests.

use std::ops::Range;
use std::time::Duration;

/// The kinds of requests in the format that are not plain HTTP.
const OTHER_KINDS: [&str; 5] = ["GRAPHQL", "GRPC", "RSOCKET", "WEBSOCKET", "WS"];

/// The requests and the variables of a file, in the order of the text.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Source {
    pub requests: Vec<Request>,
    pub definitions: Vec<Definition>,
}

/// A line such as `@host = example.com`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Definition {
    /// The line, counted from 0.
    pub line: usize,
    pub name: String,
    pub value: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Request {
    /// The lines from the separator before the request to the next one.
    pub lines: Range<usize>,
    /// The line with the method and the address.
    pub start: usize,
    /// The last line that is not empty.
    pub last: usize,
    pub name: Option<String>,
    pub method: String,
    pub address: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<Part>,
    /// The variables of `@prompt`.
    pub prompts: Vec<Prompt>,
    pub timeout: Option<Duration>,
    /// Whether the user confirms each run, because of `@note`.
    pub needs_yes: bool,
    /// Whether the request has a script or a file for the response. The plugin ignores both.
    pub has_script: bool,
    /// The reason why the request cannot run.
    pub problem: Option<String>,
}

/// A variable that the user enters before the request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Prompt {
    pub name: String,
    pub description: String,
}

/// A part of a body. A line break is between two parts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Part {
    Text(String),
    /// The content of a file. With `has_variables`, the file is UTF-8 and can contain variables.
    File {
        path: String,
        has_variables: bool,
    },
}

impl Source {
    pub fn read(text: &str) -> Self {
        let lines: Vec<_> =
            text.split('\n').map(|line| line.strip_suffix('\r').unwrap_or(line)).collect();
        let mut source = Self::default();
        let mut start = 0;
        while start < lines.len() {
            let next = lines[start + 1..].iter().position(|line| is_separator(line));
            let end = next.map_or(lines.len(), |count| start + 1 + count);
            source.read_section(&lines, start..end);
            start = end;
        }
        source
    }

    /// Reads the lines up to the next separator, which contain at most one request.
    fn read_section(&mut self, lines: &[&str], section: Range<usize>) {
        let mut request = Request { lines: section.clone(), ..Request::default() };
        let mut rest = section.clone();
        if is_separator(lines[section.start]) {
            let title = lines[section.start].trim_start_matches('#').trim();
            request.name = Some(title.to_owned()).filter(|title| !title.is_empty());
            rest.next();
        }
        let start = loop {
            let Some(line) = rest.next() else { return };
            let text = lines[line].trim();
            if text.is_empty() {
            } else if let Some(comment) = comment(text) {
                request.read_comment(comment);
            } else if let Some(definition) = definition(text) {
                let (name, value) = definition;
                self.definitions.push(Definition { line, name, value });
            } else if text.starts_with('<') {
                request.has_script = true;
                skip_script(lines, line, &mut rest);
            } else {
                break line;
            }
        };
        request.start = start;
        let mut first = lines[start].trim().to_owned();
        while let Some(line) = rest.clone().next().filter(|line| continues(lines[*line])) {
            first.push_str(lines[line].trim());
            rest.next();
        }
        request.last = rest.start - 1;
        request.read_first_line(&first);
        for line in rest.by_ref() {
            let text = lines[line].trim();
            if text.is_empty() {
                break;
            }
            request.last = line;
            if comment(text).is_none() {
                request.read_header(line, text);
            }
        }
        request.read_body(lines, rest);
        self.requests.push(request);
    }

    /// Returns the index of the request that contains a line.
    pub fn at(&self, line: usize) -> Option<usize> {
        self.requests.iter().position(|request| request.lines.contains(&line))
    }

    /// Returns the value of a variable for a request. The last definition before the end of the
    /// request takes precedence, and then the first one after it.
    pub fn value(&self, name: &str, request: &Request) -> Option<&str> {
        let mut own = self.definitions.iter().filter(|own| own.name == name).peekable();
        let first = own.peek().copied();
        let before = own.take_while(|own| own.line < request.lines.end).last();
        before.or(first).map(|own| own.value.as_str())
    }

    /// Returns the index of the last request with a name.
    pub fn named(&self, name: &str) -> Option<usize> {
        self.requests.iter().rposition(|request| request.name.as_deref() == Some(name))
    }
}

impl Request {
    /// Reads a comment, which can have a setting such as `@name login`.
    fn read_comment(&mut self, comment: &str) {
        let Some(setting) = comment.trim_start().strip_prefix('@') else { return };
        let (name, value) = setting.split_once(char::is_whitespace).unwrap_or((setting, ""));
        let value = value.trim();
        match name {
            "name" => {
                let value = value.strip_prefix('=').unwrap_or(value).trim();
                if !value.is_empty() {
                    self.name = Some(value.to_owned());
                }
            }
            "prompt" => {
                let (name, text) = value.split_once(char::is_whitespace).unwrap_or((value, ""));
                if !name.is_empty() {
                    let (name, description) = (name.to_owned(), text.trim().to_owned());
                    self.prompts.push(Prompt { name, description });
                }
            }
            "timeout" => match duration(value) {
                Some(time) => self.timeout = Some(time),
                None => self.set_problem(format!("{value} is not a time for @timeout")),
            },
            "note" => self.needs_yes = true,
            _ => {}
        }
    }

    fn set_problem(&mut self, problem: String) {
        self.problem.get_or_insert(problem);
    }

    /// Reads the line with the method and the address, such as `GET example.com HTTP/1.1`.
    fn read_first_line(&mut self, line: &str) {
        let is_method = |word: &str| {
            word.chars().all(|letter| letter.is_ascii_alphabetic() || matches!(letter, '-' | '_'))
        };
        let words = line.split_once(char::is_whitespace);
        let (method, address) = match words.filter(|(word, _)| is_method(word)) {
            Some((method, address)) => (method.to_ascii_uppercase(), address.trim()),
            None if is_method(line) => (line.to_ascii_uppercase(), ""),
            None => ("GET".to_owned(), line),
        };
        let words = address.rsplit_once(char::is_whitespace);
        let address = match words.filter(|(_, version)| version.starts_with("HTTP/")) {
            Some((address, _)) => address.trim_end(),
            None => address,
        };
        if OTHER_KINDS.contains(&&*method) {
            self.set_problem(format!("The plugin cannot send {method} requests"));
        } else if address.is_empty() {
            self.set_problem(format!("The address after {method} is missing"));
        }
        (self.method, self.address) = (method, address.to_owned());
    }

    fn read_header(&mut self, line: usize, text: &str) {
        let is_name = |name: &str| !name.is_empty() && !name.contains(char::is_whitespace);
        match text.split_once(':').filter(|(name, _)| is_name(name.trim_end())) {
            Some((name, value)) => {
                self.headers.push((name.trim_end().to_owned(), value.trim().to_owned()));
            }
            None => self.set_problem(format!(
                "Line {} is not a header. An empty line starts the body, and ### the next request",
                line + 1
            )),
        }
    }

    fn read_body(&mut self, lines: &[&str], mut rest: Range<usize>) {
        let mut texts: Vec<&str> = Vec::new();
        while let Some(line) = rest.next() {
            let text = lines[line];
            if text.trim().is_empty() {
                if !texts.is_empty() || !self.body.is_empty() {
                    texts.push("");
                }
                continue;
            }
            self.last = line;
            if is_handler(text) {
                self.has_script = true;
                self.last = skip_script(lines, line, &mut rest);
            } else if let Some(file) = file(text) {
                match file {
                    Ok(file) => {
                        self.add_text(&mut texts);
                        self.body.push(file);
                    }
                    Err(problem) => self.set_problem(problem),
                }
            } else {
                texts.push(text);
            }
        }
        while texts.last().is_some_and(|text| text.is_empty()) {
            texts.pop();
        }
        self.add_text(&mut texts);
    }

    fn add_text(&mut self, texts: &mut Vec<&str>) {
        if !texts.is_empty() {
            self.body.push(Part::Text(texts.join("\n")));
            texts.clear();
        }
    }
}

fn is_separator(line: &str) -> bool {
    line.starts_with("###")
}

/// Returns the text of a comment.
fn comment(line: &str) -> Option<&str> {
    if line.starts_with('#') {
        return Some(line.trim_start_matches('#'));
    }
    line.starts_with("//").then(|| line.trim_start_matches('/'))
}

/// Returns the name and the value in a line such as `@host = example.com`.
fn definition(line: &str) -> Option<(String, String)> {
    let (name, value) = line.strip_prefix('@')?.split_once('=')?;
    let name = name.trim();
    let is_name = !name.is_empty() && !name.contains(char::is_whitespace);
    is_name.then(|| (name.to_owned(), value.trim().to_owned()))
}

/// Whether a line continues the address in the line before it.
fn continues(line: &str) -> bool {
    let text = line.trim_start();
    !text.is_empty() && (text.len() < line.len() || text.starts_with(['?', '&']))
}

/// Whether a line of a body starts a script, or names a file for the response.
fn is_handler(line: &str) -> bool {
    let is_file = |start: &str| {
        line.strip_prefix(start).is_some_and(|rest| rest.starts_with(char::is_whitespace))
    };
    line.starts_with("> {%")
        || is_file(">") && line.trim_end().strip_suffix(".js").is_some()
        || is_file(">>")
        || is_file(">>!")
        || is_file("<>")
}

/// Skips the other lines of a script, and returns its last line.
fn skip_script(lines: &[&str], start: usize, rest: &mut Range<usize>) -> usize {
    let mut line = start;
    if lines[start].contains("{%") {
        while !lines[line].contains("%}") {
            let Some(next) = rest.next() else { break };
            line = next;
        }
    }
    line
}

/// Reads a line such as `< ./body.json` or `<@ ./body.json`.
fn file(line: &str) -> Option<Result<Part, String>> {
    let rest = line.strip_prefix('<')?;
    let (has_variables, rest) = match rest.strip_prefix('@') {
        Some(rest) => (true, rest),
        None => (false, rest),
    };
    let (encoding, path) = rest.split_once(char::is_whitespace)?;
    let path = path.trim();
    if path.is_empty() || !has_variables && !encoding.is_empty() {
        return None;
    }
    Some(match encoding.to_ascii_lowercase().as_str() {
        "" | "utf8" | "utf-8" => Ok(Part::File { path: path.to_owned(), has_variables }),
        _ => Err(format!("The plugin reads {path} only as UTF-8, not as {encoding}")),
    })
}

/// Reads a time such as `10`, `100 ms`, `5 s` or `1m`.
fn duration(text: &str) -> Option<Duration> {
    let end = text.find(|letter: char| !letter.is_ascii_digit()).unwrap_or(text.len());
    let count: u64 = text[..end].parse().ok().filter(|count| *count > 0)?;
    match text[end..].trim() {
        "ms" => Some(Duration::from_millis(count)),
        "" | "s" => Some(Duration::from_secs(count)),
        "m" => count.checked_mul(60).map(Duration::from_secs),
        _ => None,
    }
}
