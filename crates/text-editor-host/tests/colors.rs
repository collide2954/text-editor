#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

use std::fs;

use text_editor_host::serve;
use text_editor_protocol::{
    Call, Event, FileId, FromHost, Kind, Request, Span, VERSION, read, write,
};
use text_editor_text::{Change, Edit, Text};

/// The colors after some changes, put together as the window does it.
fn colors(name: &str, text: &str, changes: Vec<Change>) -> Vec<Vec<Span>> {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join(name);
    fs::write(&path, text).unwrap();
    let path = path.to_str().unwrap().to_owned();
    let mut calls = vec![Call::Hello { version: VERSION }, Call::Open { path }];
    calls.extend(changes.into_iter().map(|change| Call::Edit { file: FileId(0), change }));
    let count = calls.len() as u64 - 2;
    let mut input = Vec::new();
    for (id, call) in (0..).zip(calls) {
        write(&mut input, &Request { id, call }).unwrap();
    }
    let mut output = Vec::new();
    serve(folder.path(), &mut input.as_slice(), &mut output).unwrap();
    let mut reader = output.as_slice();
    let mut all = Vec::new();
    let mut newest = 0;
    while let Some(message) = read(&mut reader).unwrap() {
        match message {
            FromHost::Event(Event::Colors { edits, first, removed, lines, .. }) => {
                all.splice(first..first + removed, lines);
                newest = edits;
            }
            FromHost::Event(Event::Notice(notice)) => panic!("{notice}"),
            _ => {}
        }
    }
    assert!(all.is_empty() || newest == count);
    all
}

fn kinds(line: &[Span], text: &str) -> Vec<(String, Kind)> {
    let part = |span: &Span| {
        let length = (span.end - span.start) as usize;
        text.chars().skip(span.start as usize).take(length).collect()
    };
    line.iter().map(|span| (part(span), span.kind)).collect()
}

#[test]
fn a_rust_file_has_the_colors_of_its_grammar() {
    let text = "// é\nfn main() { let a = \"é\"; }";
    let lines = colors("a.rs", text, Vec::new());
    assert_eq!(kinds(&lines[0], "// é"), [("// é".into(), Kind::Comment)]);
    let second = kinds(&lines[1], text.lines().nth(1).unwrap());
    let expected = [
        ("fn", Kind::Keyword),
        ("main", Kind::Function),
        ("let", Kind::Keyword),
        ("\"é\"", Kind::Text),
    ];
    assert_eq!(second, expected.map(|(text, kind)| (text.to_owned(), kind)));
}

#[test]
fn a_file_without_a_plugin_has_no_colors() {
    assert_eq!(colors("a.txt", "fn main() {}", Vec::new()), Vec::<Vec<Span>>::new());
}

#[test]
fn colors_after_changes_equal_those_of_the_finished_text() {
    let start = "fn a() {}\n\nstruct B;\nfn c() -> u8 { 1 }\n";
    let changes = [
        vec![Edit::new(0..0, "/* é\n")],
        vec![Edit::new(14..14, " */\n"), Edit::new(20..20, "pub ")],
        vec![Edit::new(0..3, "")],
        vec![Edit::new(2..9, "é\n\n"), Edit::new(12..12, "\"")],
    ];
    let changes = changes.map(|edits| Change::new(edits).unwrap()).to_vec();
    let mut text = Text::from(start);
    for change in &changes {
        change.apply(&mut text).unwrap();
    }
    assert_eq!(colors("a.rs", start, changes), colors("a.rs", &text.to_string(), Vec::new()));
}
