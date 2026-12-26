use std::ops::Range;

use toml_parser::decoder::ScalarKind;
use toml_parser::parser::{Event, EventKind, RecursionGuard, parse_document};
use toml_parser::{ParseError, Source, Span};

/// The parser is recursive, so deeper values could exceed the stack.
const DEEPEST: u32 = 64;

/// The keys, values and tables of a TOML document in their order, each with its place. The document
/// can be unfinished. After an open bracket, reading continues at the next table header.
#[derive(Debug, Default)]
pub struct Outline {
    pub nodes: Vec<Node>,
    /// The place of the first error.
    pub error: Option<Range<usize>>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Node {
    /// The keys from the top of the document. A value in an array has the path of the array.
    pub path: Vec<String>,
    /// The bytes of the node. Those of a string include its quotes.
    pub range: Range<usize>,
    pub kind: Kind,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Kind {
    /// The last part of the path.
    Key,
    /// A string. An empty place for a value and a word without quotes count too, since they can
    /// become one.
    Text(String),
    /// A comment, or a value such as a number.
    Other,
    Array,
    /// An inline table, or a table from its header to the next one.
    Table,
}

/// An array or an inline table that is not closed yet.
struct Open {
    path: Vec<String>,
    start: usize,
    kind: Kind,
}

impl Outline {
    pub fn read(text: &str) -> Self {
        let mut outline = Self::default();
        let mut start = 0;
        while start < text.len() {
            let part = Part::read(text, start..text.len());
            let next = part.unclosed.and_then(|open| next_header(text, open));
            let (part, end) = match next {
                Some(next) => (Part::read(text, start..next), next),
                None => (part, text.len()),
            };
            outline.nodes.extend(part.nodes);
            outline.error = outline.error.or(part.error);
            start = end;
        }
        outline
    }

    /// Returns the key, value or comment at a place, which can be at its end.
    pub fn at(&self, offset: usize) -> Option<&Node> {
        self.nodes.iter().rfind(|node| {
            !matches!(node.kind, Kind::Array | Kind::Table)
                && node.range.start <= offset
                && offset <= node.range.end
        })
    }

    /// Returns the smallest array or table that contains a place.
    pub fn around(&self, offset: usize) -> Option<&Node> {
        let contains = |node: &&Node| {
            matches!(node.kind, Kind::Array | Kind::Table)
                && node.range.start < offset
                && offset <= node.range.end
        };
        self.nodes.iter().filter(contains).max_by_key(|node| node.range.start)
    }
}

/// Returns the start of the first line after `from` that looks like a table header.
fn next_header(text: &str, from: usize) -> Option<usize> {
    let mut start = from + text[from..].find('\n')? + 1;
    for line in text[start..].split_inclusive('\n') {
        let name = line.strip_prefix("[[").or(line.strip_prefix('[')).unwrap_or_default();
        if name.starts_with(|first: char| first.is_ascii_alphanumeric() || "_-".contains(first)) {
            return Some(start);
        }
        start += line.len();
    }
    None
}

/// The text up to an open bracket, or the whole text.
#[derive(Default)]
struct Part {
    nodes: Vec<Node>,
    error: Option<Range<usize>>,
    /// The start of an array or inline table without an end.
    unclosed: Option<usize>,
}

impl Part {
    fn read(text: &str, range: Range<usize>) -> Self {
        let (offset, text) = (range.start, &text[range]);
        let source = Source::new(text);
        let mut events: Vec<Event> = Vec::new();
        let mut errors: Vec<ParseError> = Vec::new();
        let tokens = source.lex().into_vec();
        parse_document(&tokens, &mut RecursionGuard::new(&mut events, DEEPEST), &mut errors);
        let mut walk = Walk { source, offset, ..Walk::default() };
        for event in events {
            walk.step(&event);
        }
        walk.close_table(text.len());
        let error = errors.iter().find_map(|error| error.unexpected().or(error.context()));
        let error = error.map(|span| span.start() + offset..span.end() + offset);
        Self { error, ..walk.part }
    }
}

struct Walk<'a> {
    source: Source<'a>,
    /// The place of the source in the whole text.
    offset: usize,
    part: Part,
    /// The path and the start of the current table.
    table: (Vec<String>, usize),
    open: Vec<Open>,
    /// The keys before the next value or the end of the header.
    keys: Vec<String>,
    is_header: bool,
}

impl Default for Walk<'_> {
    fn default() -> Self {
        Self {
            source: Source::new(""),
            offset: 0,
            part: Part::default(),
            table: (Vec::new(), 0),
            open: Vec::new(),
            keys: Vec::new(),
            is_header: false,
        }
    }
}

impl Walk<'_> {
    fn step(&mut self, event: &Event) {
        let span = event.span();
        match event.kind() {
            EventKind::StdTableOpen | EventKind::ArrayTableOpen => {
                self.close_table(span.start());
                self.keys.clear();
                self.is_header = true;
            }
            EventKind::StdTableClose | EventKind::ArrayTableClose => self.end_header(span.end()),
            EventKind::SimpleKey => {
                let mut key = String::new();
                if let Some(raw) = self.source.get(event) {
                    raw.decode_key(&mut key, &mut ());
                }
                self.keys.push(key);
                self.push(self.path(), span, Kind::Key);
            }
            EventKind::Scalar => {
                let mut value = String::new();
                let is_text = self.source.get(event).is_some_and(|raw| {
                    let kind = raw.decode_scalar(&mut value, &mut ());
                    kind == ScalarKind::String || raw.as_str().chars().all(char::is_alphabetic)
                });
                let kind = if is_text { Kind::Text(value) } else { Kind::Other };
                self.push(self.path(), span, kind);
                self.keys.clear();
            }
            EventKind::ArrayOpen => self.open(span, Kind::Array),
            EventKind::InlineTableOpen => self.open(span, Kind::Table),
            EventKind::ArrayClose | EventKind::InlineTableClose => self.close(span),
            EventKind::ValueSep => self.keys.clear(),
            EventKind::Newline if self.is_header => self.end_header(span.start()),
            EventKind::Newline if self.open.is_empty() => self.keys.clear(),
            EventKind::Comment => self.push(self.path(), span, Kind::Other),
            EventKind::Newline
            | EventKind::KeySep
            | EventKind::KeyValSep
            | EventKind::Whitespace
            | EventKind::Error => {}
        }
    }

    fn path(&self) -> Vec<String> {
        let base = match self.open.last() {
            Some(open) => &open.path[..],
            None if self.is_header => &[],
            None => &self.table.0,
        };
        [base, &self.keys].concat()
    }

    fn push(&mut self, path: Vec<String>, span: Span, kind: Kind) {
        let range = span.start() + self.offset..span.end() + self.offset;
        self.part.nodes.push(Node { path, range, kind });
    }

    fn open(&mut self, span: Span, kind: Kind) {
        self.open.push(Open { path: self.path(), start: span.start(), kind });
        self.keys.clear();
    }

    /// The parser closes an open array or table at the end of the text with an empty span.
    fn close(&mut self, span: Span) {
        if let Some(Open { path, start, kind }) = self.open.pop() {
            let end = if span.is_empty() { self.source.input().len() } else { span.start() };
            if span.is_empty() {
                self.part.unclosed = Some(start + self.offset);
            }
            self.push(path, Span::new_unchecked(start, end), kind);
        }
        self.keys.clear();
    }

    fn end_header(&mut self, end: usize) {
        self.table = (std::mem::take(&mut self.keys), end);
        self.is_header = false;
    }

    fn close_table(&mut self, end: usize) {
        let (path, start) = std::mem::take(&mut self.table);
        self.push(path, Span::new_unchecked(start, end), Kind::Table);
    }
}

/// Returns the bytes between the quotes of a string or a key. The quote at the end can be missing.
pub fn inside(text: &str, range: Range<usize>) -> Range<usize> {
    let raw = &text[range.clone()];
    let quotes = ["\"\"\"", "'''", "\"", "'"];
    let Some(quote) = quotes.into_iter().find(|quote| raw.starts_with(quote)) else {
        return range;
    };
    let is_closed = raw.len() >= 2 * quote.len() && raw.ends_with(quote);
    range.start + quote.len()..range.end - if is_closed { quote.len() } else { 0 }
}
