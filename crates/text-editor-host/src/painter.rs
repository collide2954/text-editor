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

/// How long a grammar can read one file.
const LONGEST_READ: Duration = Duration::from_secs(10);
/// How long the last colors can take when the host ends.
const LONGEST_END: Duration = Duration::from_secs(30);

/// What happens to a file with colors.
pub enum Job {
    /// The number counts the edits that the text has already.
    Open(FileId, Text, u64),
    Edit(FileId, Change),
    /// Takes the colors away.
    Close(FileId),
    /// Hands over the name of the test at a position, if one is there.
    Test(FileId, usize, Box<dyn FnOnce(&str) + Send>),
}

/// A thread that colors the files of one grammar.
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
                let name = &grammar.name;
                own.tell(Event::Notice(format!("The {name} grammar does not load: {error}")));
            }
        });
        Self { jobs, outlet }
    }

    pub fn send(&self, job: Job) {
        let _ = self.jobs.send(job);
    }

    /// Lets no more colors come, and returns how many lines of each file have some. The thread can
    /// hang in its grammar, so nobody waits for it.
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
    is_new: bool,
    /// How many lines at the start and at the end no edit has touched since the last colors.
    above: usize,
    below: usize,
}

struct Brush {
    parser: Parser,
    query: Query,
    kinds: Vec<Option<Kind>>,
    tests: Option<Tests>,
    limit: Duration,
}

/// The rules for tests, with the numbers of their two names.
struct Tests {
    query: Query,
    test: u32,
    name: u32,
}

impl Tests {
    fn new(language: &Language, rules: &str) -> Result<Self, String> {
        let query = Query::new(language, rules).map_err(|error| error.to_string())?;
        let number = |name: &str| {
            let missing = || format!("its rules for tests have no @{name}");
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
        Ok(Self { parser, query, kinds, tests, limit: LONGEST_READ })
    }

    /// The name of the innermost test around a position.
    fn test(&self, file: &Painted, position: usize) -> Option<String> {
        let (tests, tree) = (self.tests.as_ref()?, file.tree.as_ref()?);
        let (text, byte) = (file.text.to_string(), file.text.byte(position));
        let mut cursor = QueryCursor::new();
        let mut matches = cursor.matches(&tests.query, tree.root_node(), text.as_bytes());
        let mut best: Option<(usize, Range<usize>)> = None;
        while let Some(found) = matches.next() {
            let part = |index| Some(found.nodes_for_capture_index(index).next()?.byte_range());
            let (Some(whole), Some(name)) = (part(tests.test), part(tests.name)) else { continue };
            let is_around = (whole.start..=whole.end).contains(&byte);
            if is_around && best.as_ref().is_none_or(|(length, _)| whole.len() < *length) {
                best = Some((whole.len(), name));
            }
        }
        best.map(|(_, name)| text[name].to_owned())
    }

    /// Reads a text, unless the grammar fails or takes too long.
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

    /// Colors a file again. Only the lines that changed go through the rules of the grammar.
    fn lines(&mut self, file: &mut Painted) -> Option<Lines> {
        let text = file.text.to_string();
        let count = text.split('\n').count();
        let old = file.tree.take();
        let mut tree = self.read(&text, old.as_ref())?;
        // Around an error, a tree that grew from an old one can differ from a new one.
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
        (file.above, file.below) = (usize::MAX, usize::MAX);
        if above.saturating_add(below) >= count.min(file.lines.len()) {
            (above, below) = (0, 0);
        }
        let start = file.text.byte(file.text.line_start(above));
        let end = match below {
            0 => text.len(),
            _ => file.text.byte(file.text.line_start(count - below)) - 1,
        };
        let middle = self.part(&tree, &text, start..end);
        file.tree = Some(tree);
        let old = &file.lines;
        Some([&old[..above], &middle, &old[old.len() - below..]].concat())
    }

    /// The colors of whole lines.
    fn part(&self, tree: &Tree, text: &str, part: Range<usize>) -> Lines {
        let mut found = Vec::new();
        let mut cursor = QueryCursor::new();
        // An empty range would mean the whole text.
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
        // The inner part wins over the part around it, and the later rule over the earlier one.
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

/// The meaning of a name in the color rules of a grammar.
fn kind(name: &str) -> Option<Kind> {
    Some(match name.split('.').next()? {
        "keyword" => Kind::Keyword,
        "type" | "constructor" => Kind::Type,
        "function" => Kind::Function,
        "string" => Kind::Text,
        "constant" | "escape" | "number" | "boolean" => Kind::Constant,
        "comment" => Kind::Comment,
        "attribute" | "label" => Kind::Attribute,
        _ => return None,
    })
}

fn paint(grammar: &Grammar, jobs: &Receiver<Job>, tell: &impl Fn(Event)) -> Result<(), String> {
    let mut brush = Brush::new(grammar)?;
    let mut files: BTreeMap<FileId, Painted> = BTreeMap::new();
    while let Ok(first) = jobs.recv() {
        // Fast typing can add more changes in the meantime. One new tree covers them all.
        let mut waiting = Vec::new();
        let mut wanted = None;
        for job in std::iter::once(first).chain(jobs.try_iter()) {
            let id = match job {
                Job::Open(id, text, edits) => {
                    let (tree, lines) = (None, Lines::new());
                    files.insert(
                        id,
                        Painted { text, tree, edits, lines, is_new: true, above: 0, below: 0 },
                    );
                    id
                }
                Job::Edit(id, change) => {
                    let Some(file) = files.get_mut(&id) else { continue };
                    follow(file, &change);
                    id
                }
                Job::Close(id) => {
                    if let Some(file) = files.remove(&id) {
                        tell(difference(id, file.edits, &file.lines, &Lines::new(), true));
                    }
                    continue;
                }
                // Its position belongs to the text before the next change.
                Job::Test(id, position, found) => {
                    wanted = Some((id, position, found));
                    break;
                }
            };
            if !waiting.contains(&id) {
                waiting.push(id);
            }
        }
        for id in waiting {
            let Some(file) = files.get_mut(&id) else { continue };
            let Some(lines) = brush.lines(file) else {
                tell(difference(id, file.edits, &file.lines, &Lines::new(), true));
                files.remove(&id);
                let name = &grammar.name;
                tell(Event::Notice(format!(
                    "The {name} grammar failed or took too long, so this file has no more colors"
                )));
                continue;
            };
            let event = difference(id, file.edits, &file.lines, &lines, file.is_new);
            file.lines = lines;
            file.is_new = false;
            tell(event);
        }
        if let Some((id, position, found)) = wanted
            && let Some(name) = files.get(&id).and_then(|file| brush.test(file, position))
        {
            found(&name);
        }
    }
    Ok(())
}

/// Applies a change to the text, and tells the old tree which parts moved.
fn follow(file: &mut Painted, change: &Change) {
    file.edits += 1;
    if let (Some(first), Some(last)) = (change.edits().first(), change.edits().last()) {
        let end = file.text.place(file.text.len()).line;
        let after = end.saturating_sub(file.text.place(last.range.end).line);
        file.above = file.above.min(file.text.place(first.range.start).line);
        file.below = file.below.min(after);
    }
    if let Some(tree) = &mut file.tree {
        // From the end to the start, so that no edit moves the places of the next one.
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
    use crate::plugin::tests::{hanging, rust};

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

    fn painted(text: Text) -> Painted {
        let lines = Lines::new();
        Painted { text, tree: None, edits: 0, lines, is_new: true, above: 0, below: 0 }
    }

    #[test]
    fn a_grammar_that_takes_too_long_is_stopped() {
        let mut brush = Brush::new(&rust().grammar.unwrap()).unwrap();
        let text = Text::from(START.repeat(300).as_str());
        brush.limit = Duration::ZERO;
        assert!(brush.lines(&mut painted(text.clone())).is_none());
        brush.limit = LONGEST_READ;
        assert!(brush.lines(&mut painted(text)).is_some());
    }

    #[test]
    fn a_grammar_that_hangs_holds_nobody_up() {
        let (sender, told) = channel();
        let tell: Tell = Arc::new(move |event| sender.send(event).unwrap());
        let painter = Painter::start(hanging().grammar.unwrap(), tell);
        painter.send(Job::Open(FileId(0), Text::from(START), 0));
        painter.outlet.close_after(Duration::from_secs(1));
        assert!(told.recv().is_err());
    }

    #[test]
    fn colors_of_the_changed_lines_fit_those_of_the_rest() {
        let grammar = rust().grammar.unwrap();
        let brush = RefCell::new(Brush::new(&grammar).unwrap());
        let edit = (any::<prop::sample::Index>(), 0..12_usize, prop::sample::select(&PARTS[..]));
        let edits = prop::collection::vec((edit, any::<bool>()), 1..12);
        proptest!(ProptestConfig::with_cases(150), |(edits in edits)| {
            let brush = &mut *brush.borrow_mut();
            let mut file = painted(Text::from(START.repeat(3).as_str()));
            file.lines = brush.lines(&mut file).unwrap();
            file.is_new = false;
            for ((at, length, part), paints) in edits {
                let from = at.index(file.text.len() + 1);
                let to = (from + length).min(file.text.len());
                follow(&mut file, &Change::new(vec![Edit::new(from..to, part)]).unwrap());
                if paints {
                    file.lines = brush.lines(&mut file).unwrap();
                    let whole = brush.lines(&mut painted(file.text.clone())).unwrap();
                    prop_assert_eq!(&file.lines, &whole);
                }
            }
        });
    }
}
