use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::ops::{ControlFlow, Range};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;
use std::time::{Duration, Instant};

use text_editor_protocol::{Event, FileId, Kind, Span};
use text_editor_text::{Change, Edit, Text};
use tree_sitter::wasmtime::Engine;
use tree_sitter::{
    InputEdit, Language, ParseOptions, ParseState, Parser, Point, Query, QueryCursor,
    StreamingIterator, Tree, WasmStore,
};

use crate::outlet::{Outlet, Tell};
use crate::plugin::Grammar;

/// The maximum time to parse one file.
const LONGEST_READ: Duration = Duration::from_secs(10);
/// The maximum number of bytes that the parser reads again after the faults of one file.
const LONGEST_REST: usize = 16 << 20;
/// The maximum time that the last highlights can delay the exit of the host.
const LONGEST_END: Duration = Duration::from_secs(30);

/// A job for the highlighter thread.
pub enum Job {
    /// The document, and the number of edits that it already contains.
    Open(FileId, Text, u64),
    Edit(FileId, Change),
    /// Removes the highlights of a file.
    Close(FileId),
    /// Calls the function with the names of the tests at a position.
    Test(FileId, usize, Found),
    /// Calls the function with the highlights of code that is not in a file.
    Color(Vec<String>, Box<dyn FnOnce(Vec<Lines>) + Send>),
}

/// A function that receives the names of nested tests from the outermost to the innermost one, or the
/// reason why there are none.
pub type Found = Box<dyn FnOnce(Result<&[&str], String>) + Send>;

/// The highlighter thread for the files of one grammar.
pub struct Painter {
    jobs: Sender<Job>,
    outlet: Outlet,
}

impl Painter {
    pub fn start(grammar: Arc<Grammar>, tell: Tell) -> Self {
        let (jobs, waiting) = channel();
        let outlet = Outlet::new(tell);
        let own = outlet.clone();
        thread::spawn(move || {
            if let Err(error) = paint(&grammar, &waiting, &|event| own.tell(event)) {
                let reason = not_loaded(&grammar, &error);
                own.tell(Event::Notice(reason.clone()));
                for job in waiting {
                    if let Job::Test(_, _, found) = job {
                        found(Err(reason.clone()));
                    }
                }
            }
        });
        Self { jobs, outlet }
    }

    pub fn send(&self, job: Job) {
        let _ = self.jobs.send(job);
    }

    /// Discards all further highlights, and returns the number of highlighted lines of each file.
    /// It does not wait for the thread, which can hang in its grammar.
    pub fn end(&self) -> BTreeMap<FileId, usize> {
        self.outlet.close()
    }
}

impl Drop for Painter {
    fn drop(&mut self) {
        self.outlet.close_after(LONGEST_END);
    }
}

type Lines = Vec<Vec<Span>>;

struct Painted {
    text: Text,
    tree: Option<Tree>,
    edits: u64,
    lines: Lines,
    /// The highlights without the ones of code in other languages, if the grammar looks for such
    /// code.
    base: Option<Lines>,
    /// The code in other languages from the last highlighting.
    inner: Vec<Inner>,
    is_new: bool,
    /// Whether the last highlighting needed more than one tree.
    has_parts: bool,
    /// The number of lines at the start (`above`) and at the end (`below`) that are unchanged since
    /// the last highlighting.
    above: usize,
    below: usize,
}

impl Painted {
    const fn new(text: Text, edits: u64) -> Self {
        Self {
            text,
            tree: None,
            edits,
            lines: Lines::new(),
            base: None,
            inner: Vec::new(),
            is_new: true,
            has_parts: false,
            above: 0,
            below: 0,
        }
    }
}

/// Code inside another language, with the index of its grammar in `Injections`.
struct Inner {
    language: usize,
    text: String,
    lines: Lines,
}

struct Brush {
    parser: Parser,
    query: Query,
    kinds: Vec<Option<Kind>>,
    tests: Option<Tests>,
    injections: Option<Injections>,
    /// Whether the parser starts again after a fault that ends the tree.
    resumes: bool,
    limit: Duration,
}

/// The query for code in other languages, with their grammars.
struct Injections {
    query: Query,
    content: u32,
    /// The index of the grammar for each pattern of the query.
    languages: Vec<Option<usize>>,
    grammars: Vec<Arc<Grammar>>,
    /// The brush of each grammar that a file has needed, or `None` after the grammar failed.
    brushes: BTreeMap<usize, Option<Brush>>,
    /// The reasons why grammars failed, which the user has not seen yet.
    failures: Vec<String>,
}

impl Injections {
    fn new(language: &Language, rules: &str, grammars: &[Arc<Grammar>]) -> Result<Self, String> {
        let query = Query::new(language, rules).map_err(|error| error.to_string())?;
        let content = query.capture_index_for_name("injection.content");
        let content = content.ok_or("the injection query lacks the capture @injection.content")?;
        let index = |pattern| {
            let mut settings = query.property_settings(pattern).iter();
            let name = settings.find(|setting| &*setting.key == "injection.language")?;
            grammars.iter().position(|grammar| Some(&*grammar.name) == name.value.as_deref())
        };
        let languages = (0..query.pattern_count()).map(index).collect();
        let (grammars, brushes) = (grammars.to_vec(), BTreeMap::new());
        Ok(Self { query, content, languages, grammars, brushes, failures: Vec::new() })
    }

    /// Finds the code in other languages, and adds its highlights to those of the whole document.
    /// Unchanged code keeps the ones from `old`.
    fn paint(&mut self, tree: &Tree, text: &str, old: &[Inner], lines: &mut Lines) -> Vec<Inner> {
        let mut cursor = QueryCursor::new();
        let mut matches = cursor.matches(&self.query, tree.root_node(), text.as_bytes());
        let mut found = Vec::new();
        while let Some(matched) = matches.next() {
            let language = self.languages.get(matched.pattern_index).copied().flatten();
            let Some(language) = language else { continue };
            for node in matched.nodes_for_capture_index(self.content) {
                found.push((language, node.byte_range(), node.start_position()));
            }
        }
        let mut inner = Vec::new();
        for (language, range, start) in found {
            let part = &text[range.clone()];
            let known = old.iter().find(|old| old.language == language && old.text == part);
            let own = known.map(|known| known.lines.clone());
            let Some(own) = own.or_else(|| self.lines(language, part)) else { continue };
            let before = text[range.start - start.column..range.start].chars().count();
            insert(lines, start.row, u32::try_from(before).unwrap_or(u32::MAX), &own, part);
            inner.push(Inner { language, text: part.to_owned(), lines: own });
        }
        inner
    }

    /// Returns the highlights of code in the language with this index.
    fn lines(&mut self, language: usize, text: &str) -> Option<Lines> {
        let grammar = &self.grammars[language];
        let failures = &mut self.failures;
        let brush = self.brushes.entry(language).or_insert_with(|| {
            let failed = |error: String| failures.push(not_loaded(grammar, &error));
            Brush::new(grammar).map_err(failed).ok()
        });
        let own = brush.as_mut()?;
        let tree = own.read(text, None);
        if tree.is_none() {
            self.failures.push(format!("{}, so its code is not highlighted", failure(grammar)));
            *brush = None;
            return None;
        }
        own.part(&tree?, text, 0..text.len()).into()
    }
}

/// Adds the highlights of a part of the document that starts in the line `row` after `before`
/// characters. They replace the highlights there.
fn insert(lines: &mut Lines, row: usize, before: u32, inner: &Lines, text: &str) {
    for (index, (own, content)) in inner.iter().zip(text.split('\n')).enumerate() {
        let Some(line) = lines.get_mut(row + index) else { return };
        let start = if index == 0 { before } else { 0 };
        let end = start.saturating_add(u32::try_from(content.chars().count()).unwrap_or(u32::MAX));
        line.retain(|span| span.end <= start || span.start >= end);
        let at = line.partition_point(|span| span.end <= start);
        let moved =
            |span: &Span| Span { start: span.start + start, end: span.end + start, ..*span };
        line.splice(at..at, own.iter().map(moved));
    }
}

fn not_loaded(grammar: &Grammar, error: &str) -> String {
    format!("Could not load the {} grammar: {error}", grammar.name)
}

fn failure(grammar: &Grammar) -> String {
    format!("The {} grammar failed or timed out", grammar.name)
}

/// The query for tests, with the indexes of its captures `@test` and `@name`.
struct Tests {
    query: Query,
    test: u32,
    name: u32,
}

impl Tests {
    fn new(language: &Language, rules: &str) -> Result<Self, String> {
        let query = Query::new(language, rules).map_err(|error| error.to_string())?;
        let number = |name: &str| {
            let missing = || format!("the test query lacks the capture @{name}");
            query.capture_index_for_name(name).ok_or_else(missing)
        };
        let (test, name) = (number("test")?, number("name")?);
        Ok(Self { query, test, name })
    }
}

impl Brush {
    fn new(grammar: &Grammar) -> Result<Self, String> {
        let engine = Engine::default();
        let mut store = WasmStore::new(&engine).map_err(|error| error.to_string())?;
        let language: Language =
            store.load_language(&grammar.name, &grammar.wasm).map_err(|error| error.to_string())?;
        let mut parser = Parser::new();
        parser.set_wasm_store(store).map_err(|error| error.to_string())?;
        parser.set_language(&language).map_err(|error| error.to_string())?;
        let query =
            Query::new(&language, &grammar.highlights).map_err(|error| error.to_string())?;
        let kinds = query.capture_names().iter().map(|name| kind(name)).collect();
        let tests = grammar.tests.as_ref().map(|rules| Tests::new(&language, rules)).transpose()?;
        let injections = grammar.injections.as_ref();
        let injections = injections.map(|rules| Injections::new(&language, rules, &grammar.inner));
        let injections = injections.transpose()?;
        let (resumes, limit) = (grammar.resumes, LONGEST_READ);
        Ok(Self { parser, query, kinds, tests, injections, resumes, limit })
    }

    /// Returns the names of the tests that contain a position, from the outermost to the innermost one.
    fn tests(&self, file: &Painted, position: usize) -> Vec<String> {
        let (Some(tests), Some(tree)) = (&self.tests, &file.tree) else { return Vec::new() };
        let (text, byte) = (file.text.to_string(), file.text.byte(position));
        let mut cursor = QueryCursor::new();
        let mut matches = cursor.matches(&tests.query, tree.root_node(), text.as_bytes());
        let mut names = BTreeMap::new();
        while let Some(found) = matches.next() {
            let part = |index| Some(found.nodes_for_capture_index(index).next()?.byte_range());
            let (Some(whole), Some(name)) = (part(tests.test), part(tests.name)) else { continue };
            if (whole.start..=whole.end).contains(&byte) {
                names.insert((Reverse(whole.len()), whole.start), text[name].to_owned());
            }
        }
        names.into_values().collect()
    }

    /// Parses a file. Returns `None` if the grammar fails or takes too long.
    fn read(&mut self, text: &str, old: Option<&Tree>) -> Option<Tree> {
        let start = Instant::now();
        let limit = self.limit;
        let mut watch = |_: &ParseState| {
            if start.elapsed() > limit { ControlFlow::Break(()) } else { ControlFlow::Continue(()) }
        };
        let options = ParseOptions::new().progress_callback(&mut watch);
        let mut rest = |byte: usize, _| text.as_bytes().get(byte..).unwrap_or_default();
        let tree = self.parser.parse_with_options(&mut rest, old, Some(options));
        if tree.is_none() {
            self.parser.reset();
        }
        tree
    }

    /// Returns the highlights of code that is not in a file, or none if the grammar fails.
    fn code(&mut self, text: &str) -> Lines {
        let tree = self.read(text, None);
        tree.map_or_else(Lines::new, |tree| self.part(&tree, text, 0..text.len()))
    }

    /// Parses a file again and returns its highlights. The highlight query runs only on the changed
    /// lines.
    fn lines(&mut self, file: &mut Painted) -> Option<Lines> {
        let text = file.text.to_string();
        let count = text.split('\n').count();
        // After a fault that ended the tree, the next one usually has it too. Then an incremental parse
        // is only extra work.
        let old = file.tree.take().filter(|_| !file.has_parts);
        let mut tree = self.read(&text, old.as_ref())?;
        // Near a syntax error, the tree of an incremental parse can differ from that of a full
        // parse.
        if old.is_some() && tree.root_node().has_error() {
            tree = self.read(&text, None)?;
        }
        let (mut above, mut below) = (0, 0);
        if let (Some(old), false) = (&old, file.is_new) {
            (above, below) = (file.above, file.below);
            for range in old.changed_ranges(&tree) {
                above = above.min(range.start_point.row);
                below = below.min((count - 1).saturating_sub(range.end_point.row));
            }
        }
        let parts = if self.resumes { self.resume(&tree, &text) } else { Vec::new() };
        // The changed ranges are only those of the first tree.
        if !parts.is_empty() {
            (above, below) = (0, 0);
        }
        file.has_parts = !parts.is_empty();
        (file.above, file.below) = (usize::MAX, usize::MAX);
        let old = file.base.as_ref().unwrap_or(&file.lines);
        if above.saturating_add(below) >= count.min(old.len()) {
            (above, below) = (0, 0);
        }
        let start = file.text.byte(file.text.line_start(above));
        let end = match below {
            0 => text.len(),
            _ => file.text.byte(file.text.line_start(count - below)) - 1,
        };
        let end = parts.first().map_or(end, |(next, _)| next - 1);
        let mut middle = self.part(&tree, &text, start..end);
        let ends = parts.iter().skip(1).map(|(next, _)| next - 1).chain([text.len()]);
        for ((start, tree), end) in parts.iter().zip(ends) {
            middle.extend(self.part(tree, &text[*start..], 0..end - start));
        }
        let mut lines = [&old[..above], &middle, &old[old.len() - below..]].concat();
        if let Some(injections) = &mut self.injections {
            file.base = Some(lines.clone());
            file.inner = injections.paint(&tree, &text, &file.inner, &mut lines);
        }
        file.tree = Some(tree);
        Some(lines)
    }

    /// Parses the rest of a text again after each fault that ends the tree, from the next line on.
    /// Returns the byte where each part starts, with its tree.
    fn resume(&mut self, tree: &Tree, text: &str) -> Vec<(usize, Tree)> {
        let (mut start, mut tree, mut length) = (0, tree.clone(), 0);
        let mut parts = Vec::new();
        while let Some(end) = end_of(&tree, &text[start..]) {
            let Some(line) = text[start + end..].find('\n') else { break };
            start += end + line + 1;
            length += text.len() - start;
            if length > LONGEST_REST {
                break;
            }
            let Some(next) = self.read(&text[start..], None) else { break };
            parts.push((start, next.clone()));
            tree = next;
        }
        parts
    }

    /// Returns the highlights of a range of whole lines.
    fn part(&self, tree: &Tree, text: &str, part: Range<usize>) -> Lines {
        let mut found = Vec::new();
        let mut cursor = QueryCursor::new();
        // `QueryCursor` interprets an empty range as the whole file.
        if !part.is_empty() {
            cursor.set_byte_range(part.clone());
        }
        let mut captures = cursor.captures(&self.query, tree.root_node(), text.as_bytes());
        while let Some((matched, index)) = captures.next() {
            let capture = matched.captures()[*index];
            let name = usize::try_from(capture.index).unwrap_or_default();
            if let Some(kind) = self.kinds.get(name).copied().flatten() {
                found.push((capture.node.byte_range(), matched.pattern_index, kind));
            }
        }
        // An inner node takes precedence over its parents, and a later pattern over an earlier one.
        found.sort_by_key(|(range, rule, _)| (range.start, Reverse(range.end), *rule));
        let mut painted = vec![None; part.len()];
        for (range, _, kind) in found {
            let (from, to) = (range.start.max(part.start), range.end.min(part.end));
            if from < to {
                painted[from - part.start..to - part.start].fill(Some(kind));
            }
        }
        let mut start = 0;
        let lines = text[part].split('\n').map(|line| {
            let spans = spans(line, &painted[start..start + line.len()]);
            start += line.len() + 1;
            spans
        });
        lines.collect()
    }
}

/// Returns the end of the tree if the parser skipped the rest of the text after a fault.
fn end_of(tree: &Tree, text: &str) -> Option<usize> {
    let mut node = tree.root_node();
    loop {
        let last = node.child_count().checked_sub(1).and_then(|last| node.child(last));
        let end = last.map_or(node.start_byte(), |last| last.end_byte());
        if node.is_error() && !text[end..].trim().is_empty() {
            return Some(end);
        }
        node = last?;
    }
}

fn spans(line: &str, painted: &[Option<Kind>]) -> Vec<Span> {
    let mut spans: Vec<Span> = Vec::new();
    for (column, (byte, _)) in (0_u32..).zip(line.char_indices()) {
        let Some(kind) = painted[byte] else { continue };
        match spans.last_mut() {
            Some(last) if last.end == column && last.kind == kind => last.end += 1,
            _ => spans.push(Span { start: column, end: column + 1, kind }),
        }
    }
    spans
}

/// Returns the kind of highlight for a capture name in the highlight query.
fn kind(name: &str) -> Option<Kind> {
    Some(match name.split('.').next()? {
        "keyword" => Kind::Keyword,
        "type" | "constructor" => Kind::Type,
        "function" => Kind::Function,
        "string" => Kind::Text,
        "constant" | "escape" | "number" | "boolean" => Kind::Constant,
        "comment" => Kind::Comment,
        "tag" => Kind::Tag,
        "attribute" | "label" => Kind::Attribute,
        _ => return None,
    })
}

fn paint(grammar: &Grammar, jobs: &Receiver<Job>, tell: &impl Fn(Event)) -> Result<(), String> {
    let mut brush = Brush::new(grammar)?;
    let failure = failure(grammar);
    // A file is `None` after the grammar failed for it.
    let mut files: BTreeMap<FileId, Option<Painted>> = BTreeMap::new();
    while let Ok(first) = jobs.recv() {
        // Fast typing can queue several edits. One parse covers all of them.
        let mut waiting = Vec::new();
        let mut wanted = None;
        for job in std::iter::once(first).chain(jobs.try_iter()) {
            let id = match job {
                Job::Open(id, text, edits) => {
                    files.insert(id, Some(Painted::new(text, edits)));
                    id
                }
                Job::Edit(id, change) => {
                    let Some(Some(file)) = files.get_mut(&id) else { continue };
                    follow(file, &change);
                    id
                }
                Job::Close(id) => {
                    if let Some(file) = files.remove(&id).flatten() {
                        tell(difference(id, file.edits, &file.lines, &Lines::new(), true));
                    }
                    continue;
                }
                // The position is valid only before the next edit, so this job ends the batch.
                Job::Test(id, position, found) => {
                    wanted = Some((id, position, found));
                    break;
                }
                Job::Color(code, told) => {
                    told(code.iter().map(|code| brush.code(code)).collect());
                    continue;
                }
            };
            if !waiting.contains(&id) {
                waiting.push(id);
            }
        }
        for id in waiting {
            let Some(Some(file)) = files.get_mut(&id) else { continue };
            let Some(lines) = brush.lines(file) else {
                tell(difference(id, file.edits, &file.lines, &Lines::new(), true));
                files.insert(id, None);
                tell(Event::Notice(format!("{failure}, so highlighting is off in this file")));
                continue;
            };
            let event = difference(id, file.edits, &file.lines, &lines, file.is_new);
            file.lines = lines;
            file.is_new = false;
            tell(event);
            let failures = brush.injections.as_mut().map(|injections| &mut injections.failures);
            failures
                .into_iter()
                .flat_map(std::mem::take)
                .for_each(|text| tell(Event::Notice(text)));
        }
        if let Some((id, position, found)) = wanted {
            let names = match files.get(&id) {
                Some(None) => {
                    found(Err(format!("{failure}, so the tests of this file are unknown")));
                    continue;
                }
                Some(Some(file)) => brush.tests(file, position),
                None => Vec::new(),
            };
            let names: Vec<_> = names.iter().map(String::as_str).collect();
            found(if names.is_empty() { Err("No test at the cursor".into()) } else { Ok(&names) });
        }
    }
    Ok(())
}

/// Applies a change to the text, and shifts the positions in the old tree for the incremental
/// parse.
fn follow(file: &mut Painted, change: &Change) {
    file.edits += 1;
    if let (Some(first), Some(last)) = (change.edits().first(), change.edits().last()) {
        let end = file.text.place(file.text.len()).line;
        let after = end.saturating_sub(file.text.place(last.range.end).line);
        file.above = file.above.min(file.text.place(first.range.start).line);
        file.below = file.below.min(after);
    }
    if let Some(tree) = &mut file.tree {
        // In reverse order, so that no edit shifts the positions of the next one.
        for edit in change.edits().iter().rev() {
            tree.edit(&input_edit(&file.text, edit));
        }
    }
    if change.apply(&mut file.text).is_err() {
        file.tree = None;
    }
}

fn input_edit(text: &Text, edit: &Edit) -> InputEdit {
    let point = |position: usize| {
        let row = text.place(position).line;
        Point { row, column: text.byte(position) - text.byte(text.line_start(row)) }
    };
    let (start, old_end) = (point(edit.range.start), point(edit.range.end));
    let start_byte = text.byte(edit.range.start);
    let last = edit.text.rsplit('\n').next().unwrap_or_default();
    let new_lines = edit.text.matches('\n').count();
    let before = if new_lines == 0 { start.column } else { 0 };
    InputEdit {
        start_byte,
        old_end_byte: text.byte(edit.range.end),
        new_end_byte: start_byte + edit.text.len(),
        start_position: start,
        old_end_position: old_end,
        new_end_position: Point { row: start.row + new_lines, column: before + last.len() },
    }
}

fn difference(file: FileId, edits: u64, old: &Lines, new: &Lines, all: bool) -> Event {
    let same = |pairs: usize| if all { 0 } else { pairs };
    let first = same(old.iter().zip(new).take_while(|(old, new)| old == new).count());
    let rest = old.iter().skip(first).rev().zip(new.iter().skip(first).rev());
    let last = same(rest.take_while(|(old, new)| old == new).count());
    Event::Colors {
        file,
        edits,
        first,
        removed: old.len() - first - last,
        lines: new[first..new.len() - last].to_vec(),
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use proptest::prelude::*;

    use super::*;
    use crate::plugin::tests::{failing, hanging, html, rust, toml_json_yaml};

    const PARTS: [&str; 13] = [
        "",
        "\n",
        "\"",
        "/*",
        "*/",
        "//",
        "{",
        "}",
        "(",
        "fn é() {}\n",
        "let a = 1;\n",
        "r#\"",
        "x!",
    ];
    const START: &str =
        "/// é\nfn a(b: u8) -> u8 {\n    let c = \"d\n e\"; // f\n    b + 1\n}\n\nstruct G;\n";

    #[test]
    fn a_grammar_that_takes_too_long_is_stopped() {
        let mut brush = Brush::new(&rust().grammars.remove(0)).unwrap();
        let text = Text::from(START.repeat(300).as_str());
        brush.limit = Duration::ZERO;
        assert!(brush.lines(&mut Painted::new(text.clone(), 0)).is_none());
        brush.limit = LONGEST_READ;
        assert!(brush.lines(&mut Painted::new(text, 0)).is_some());
    }

    /// Returns the notices for a file with an edit, and the answer for its tests.
    fn test_in(grammar: Arc<Grammar>) -> (Vec<Event>, Result<String, String>) {
        let (sender, told) = channel();
        let (answer, answers) = channel();
        let painter = Painter::start(grammar, Arc::new(move |event| sender.send(event).unwrap()));
        painter.send(Job::Open(FileId(0), Text::from(START), 0));
        let change = Change::new(vec![Edit::new(0..0, "//\n")]).unwrap();
        painter.send(Job::Edit(FileId(0), change));
        let found = move |names: Result<&[&str], String>| {
            answer.send(names.map(|names| names.join(" "))).unwrap();
        };
        painter.send(Job::Test(FileId(0), 0, Box::new(found)));
        let answer = answers.recv().unwrap();
        let notices = told.try_iter().filter(|event| matches!(event, Event::Notice(_)));
        (notices.collect(), answer)
    }

    #[test]
    fn code_outside_of_a_file_has_colors() {
        let colors = |grammar| {
            let (told, colors) = channel();
            let painter = Painter::start(grammar, Arc::new(|_| {}));
            let code = vec!["fn a() -> u8".into(), "\n// b".into()];
            let tell = Box::new(move |colors| told.send(colors).unwrap());
            painter.send(Job::Color(code, tell));
            colors.recv().ok()
        };
        let span = |start, end, kind| Span { start, end, kind };
        let kinds =
            |lines: &Lines| lines.iter().map(|line| line.first().copied()).collect::<Vec<_>>();
        let known = colors(rust().grammars.remove(0)).unwrap();
        assert_eq!(kinds(&known[0]), [Some(span(0, 2, Kind::Keyword))]);
        assert_eq!(kinds(&known[1]), [None, Some(span(0, 4, Kind::Comment))]);
        assert_eq!(colors(failing().grammars.remove(0)), Some(vec![Lines::new(), Lines::new()]));
    }

    #[test]
    fn a_failed_grammar_is_the_reason_for_no_test() {
        let (notices, answer) = test_in(rust().grammars.remove(0));
        assert_eq!((notices, answer), (Vec::new(), Err("No test at the cursor".into())));
        let failure = "The rust grammar failed or timed out, so ";
        let (notices, answer) = test_in(failing().grammars.remove(0));
        let off = format!("{failure}highlighting is off in this file");
        assert_eq!(notices, [Event::Notice(off)]);
        assert_eq!(answer, Err(format!("{failure}the tests of this file are unknown")));
        let mut grammar = rust().grammars.remove(0);
        Arc::get_mut(&mut grammar).unwrap().wasm.clear();
        let (notices, answer) = test_in(grammar);
        let reason = answer.unwrap_err();
        assert!(reason.starts_with("Could not load the rust grammar: "), "{reason}");
        assert_eq!(notices, [Event::Notice(reason)]);
    }

    #[test]
    fn a_failed_grammar_for_inner_code_leaves_the_other_colors() {
        let mut plugin = html();
        let mut grammar = plugin.grammars.remove(0);
        drop(plugin);
        let inner = &mut Arc::get_mut(&mut grammar).unwrap().inner;
        let css = inner.iter_mut().find(|inner| inner.name == "css").unwrap();
        Arc::get_mut(css).unwrap().wasm.clear();
        let mut brush = Brush::new(&grammar).unwrap();
        let text = Text::from("<style>a {}</style><script>let b</script><style>c {}</style>");
        let mut file = Painted::new(text, 0);
        for _ in 0..2 {
            let lines = brush.lines(&mut file).unwrap();
            let kinds: Vec<_> = lines[0].iter().map(|span| span.kind).collect();
            let expected = [&[Kind::Tag; 3][..], &[Kind::Keyword], &[Kind::Tag; 3]].concat();
            assert_eq!(kinds, expected);
        }
        let failures = brush.injections.unwrap().failures;
        assert_eq!(failures.len(), 1);
        assert!(failures[0].starts_with("Could not load the css grammar: "), "{failures:?}");
    }

    #[test]
    fn a_grammar_that_hangs_holds_nobody_up() {
        let (sender, told) = channel();
        let tell: Tell = Arc::new(move |event| sender.send(event).unwrap());
        let painter = Painter::start(hanging().grammars.remove(0), tell);
        painter.send(Job::Open(FileId(0), Text::from(START), 0));
        painter.outlet.close_after(Duration::from_secs(1));
        assert!(told.recv().is_err());
    }

    #[test]
    fn colors_of_the_changed_lines_fit_those_of_the_rest() {
        check_changes(&rust().grammars.remove(0), START, &PARTS);
    }

    #[test]
    fn colors_after_a_fault_fit_the_whole_file() {
        const PARTS: [&str; 14] =
            ["", "\n", "\"", "'", "- ", ": ", " ", "[", "{", "|\n", "&", "#", "é", "\n  a: b\n"];
        let start = "on: [push]\njobs:\n  - é: \"b\" # c\n    run: |\n      echo\n";
        check_changes(&toml_json_yaml().grammars[3], start, &PARTS);
    }

    #[test]
    fn colors_go_on_after_a_fault() {
        let grammar = &toml_json_yaml().grammars[3];
        let mut brush = Brush::new(grammar).unwrap();
        let mut colors = |text: &str| brush.lines(&mut Painted::new(Text::from(text), 0)).unwrap();
        let rest = "    steps:\n      - run: 1\n  test:\n".repeat(3);
        let whole = colors(&format!("jobs:\n  lint:\n{rest}"));
        for fault in
            ["    a: b: c\n", "    a: &\n", "    \"a\" b\n", "    a: 1\n   x:\n", "    a: @b\n"]
        {
            let lines = colors(&format!("jobs:\n  lint:\n{fault}{rest}"));
            let from = lines.len() - rest.split('\n').count();
            assert_eq!(lines[..2], whole[..2], "{fault}");
            assert_eq!(lines[from..], whole[2..], "{fault}");
        }
        // Without the key, nothing after a fault has colors.
        brush.resumes = false;
        let text = format!("jobs:\n  lint:\n    a: b: c\n{rest}");
        let lines = brush.lines(&mut Painted::new(Text::from(text.as_str()), 0)).unwrap();
        assert!(lines[3..].iter().all(Vec::is_empty));
    }

    #[test]
    fn colors_of_code_inside_html_fit_the_whole_file() {
        const PARTS: [&str; 14] = [
            "",
            "\n",
            "\"",
            "/*",
            "*/",
            "<!--",
            "-->",
            "<",
            ">",
            "{",
            "</script>",
            "<style>",
            "é",
            "<p>\n",
        ];
        let start = "<p>é</p>\n<script>let a = `\nb`;</script><script>c(1)</script>\n\
            <style>\nd { e: 1px }\n</style>\n";
        check_changes(&html().grammars.remove(0), start, &PARTS);
    }

    fn check_changes(grammar: &Grammar, start: &str, parts: &'static [&'static str]) {
        let brush = RefCell::new(Brush::new(grammar).unwrap());
        let edit = (any::<prop::sample::Index>(), 0..12_usize, prop::sample::select(parts));
        let edits = prop::collection::vec((edit, any::<bool>()), 1..12);
        proptest!(ProptestConfig::with_cases(150), |(edits in edits)| {
            let brush = &mut *brush.borrow_mut();
            let mut file = Painted::new(Text::from(start.repeat(3).as_str()), 0);
            file.lines = brush.lines(&mut file).unwrap();
            file.is_new = false;
            for ((at, length, part), paints) in edits {
                let from = at.index(file.text.len() + 1);
                let to = (from + length).min(file.text.len());
                follow(&mut file, &Change::new(vec![Edit::new(from..to, part)]).unwrap());
                if paints {
                    file.lines = brush.lines(&mut file).unwrap();
                    let whole = brush.lines(&mut Painted::new(file.text.clone(), 0)).unwrap();
                    prop_assert_eq!(&file.lines, &whole);
                }
            }
        });
    }
}
