use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;

use text_editor_protocol::{Event, FileId, Kind, Span};
use text_editor_text::{Change, Edit, Text};
use tree_sitter::wasmtime::Engine;
use tree_sitter::{
    InputEdit, Language, Parser, Point, Query, QueryCursor, StreamingIterator, Tree, WasmStore,
};

use crate::plugin::Grammar;

/// What happens to a file with colors.
#[derive(Debug)]
pub enum Job {
    Open(FileId, Text),
    Edit(FileId, Change),
    Close(FileId),
}

/// Starts a thread that colors the files of one grammar. It ends with its sender.
pub fn start(grammar: Grammar, tell: impl Fn(Event) + Send + 'static) -> Sender<Job> {
    let (sender, jobs) = channel();
    thread::spawn(move || {
        if let Err(error) = paint(&grammar, &jobs, &tell) {
            tell(Event::Notice(format!("The {} grammar does not load: {error}", grammar.name)));
        }
    });
    sender
}

type Lines = Vec<Vec<Span>>;

struct Painted {
    text: Text,
    tree: Option<Tree>,
    edits: u64,
    lines: Lines,
    is_new: bool,
}

struct Brush {
    parser: Parser,
    query: Query,
    kinds: Vec<Option<Kind>>,
}

impl Brush {
    fn new(grammar: &Grammar) -> Result<Self, String> {
        let engine = Engine::default();
        let mut store = WasmStore::new(&engine).map_err(|error| error.to_string())?;
        let language: Language =
            store.load_language(&grammar.name, grammar.wasm).map_err(|error| error.to_string())?;
        let mut parser = Parser::new();
        parser.set_wasm_store(store).map_err(|error| error.to_string())?;
        parser.set_language(&language).map_err(|error| error.to_string())?;
        let query = Query::new(&language, grammar.highlights).map_err(|error| error.to_string())?;
        let kinds = query.capture_names().iter().map(|name| kind(name)).collect();
        Ok(Self { parser, query, kinds })
    }

    fn lines(&mut self, file: &mut Painted) -> Lines {
        let text = file.text.to_string();
        file.tree = self.parser.parse(&text, file.tree.as_ref());
        let Some(tree) = &file.tree else { return Lines::new() };
        let mut found = Vec::new();
        let mut cursor = QueryCursor::new();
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
        let mut painted = vec![None; text.len()];
        for (range, _, kind) in found {
            painted[range].fill(Some(kind));
        }
        let mut start = 0;
        let lines = text.split('\n').map(|line| {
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
        for job in std::iter::once(first).chain(jobs.try_iter()) {
            let id = match job {
                Job::Open(id, text) => {
                    let (tree, lines) = (None, Lines::new());
                    files.insert(id, Painted { text, tree, edits: 0, lines, is_new: true });
                    id
                }
                Job::Edit(id, change) => {
                    let Some(file) = files.get_mut(&id) else { continue };
                    follow(file, &change);
                    id
                }
                Job::Close(id) => {
                    files.remove(&id);
                    continue;
                }
            };
            if !waiting.contains(&id) {
                waiting.push(id);
            }
        }
        for id in waiting {
            let Some(file) = files.get_mut(&id) else { continue };
            let lines = brush.lines(file);
            let event = difference(id, file.edits, &file.lines, &lines, file.is_new);
            file.lines = lines;
            file.is_new = false;
            tell(event);
        }
    }
    Ok(())
}

/// Applies a change to the text, and tells the old tree which parts moved.
fn follow(file: &mut Painted, change: &Change) {
    file.edits += 1;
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
