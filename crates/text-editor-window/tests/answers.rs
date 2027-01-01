//! Answers arrive at any time, and the text of the window stays the text of the host.
#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod session;

use std::collections::BTreeMap;

use proptest::prelude::*;
use proptest::sample::Index;
use session::Session;
use text_editor_protocol::{
    Action, ActionId, ActionKind, Answer, Call, Entry, Event, FileChange, FileId, Form, FoundFile,
    FoundPart, Kind, Language, Passage, Problem, Reference, Request, Signature, Span, Spot, Symbol,
};
use text_editor_text::{Change, Edit, Text};

const KEYS: [&str; 58] = [
    "a",
    "b",
    "a",
    ".",
    "(",
    ",",
    ":",
    "{",
    "}",
    "SPC",
    "RET",
    "TAB",
    "S-TAB",
    "DEL",
    "C-d",
    "M-DEL",
    "C-k",
    "left",
    "right",
    "up",
    "down",
    "C-S-down",
    "C-z",
    "C-S-z",
    "C-g",
    "S-right",
    "C-x h",
    "C-=",
    "M-=",
    "C-x b RET",
    "C-x C-s",
    "M-.",
    "M-,",
    "M-?",
    "M-g i",
    "C-x p f",
    "a RET",
    "C-x p s",
    "C-x p s a",
    "C-x p g a",
    "C-x p g C-s RET",
    "C-x p r a RET b",
    "M-%",
    "M-k",
    "C-RET",
    "C-x o",
    "C-n C-e",
    "C-c r c RET",
    "C-c a",
    "C-c f",
    "RET",
    "C-h .",
    "q",
    "C-x s",
    "C-x k",
    "C-x k d",
    "C-x k s",
    "C-x C-f / c . r s RET",
];
const PATHS: [&str; 3] = ["/a.rs", "/b.rs", "/c.rs"];
const DISK: &str = "ab a.b\n\na: ab";

type Files = BTreeMap<FileId, (&'static str, Text)>;

/// The host has the files as they are after the calls so far.
#[derive(Default)]
struct Host {
    files: Files,
    /// The text of each file on the disk.
    disk: BTreeMap<FileId, String>,
    /// How many files were opened after the first one.
    opened: u32,
    /// The calls without an answer, each with the files at its time.
    waiting: Vec<(Request, Files)>,
}

/// What the tests choose freely.
#[derive(Clone, Debug)]
struct Choice {
    which: Index,
    places: [Index; 4],
    new: String,
    fails: bool,
}

fn choice() -> impl Strategy<Value = Choice> {
    (any::<Index>(), any::<[Index; 4]>(), "[ab\n]{0,4}", prop::bool::weighted(0.1))
        .prop_map(|(which, places, new, fails)| Choice { which, places, new, fails })
}

impl Host {
    fn read(&mut self, calls: &mut Vec<Request>) {
        for request in calls.drain(..) {
            match &request.call {
                Call::Edit { file, change } => {
                    change.apply(&mut self.files.get_mut(file).unwrap().1).unwrap();
                }
                Call::Close { file } => {
                    self.files.remove(file);
                }
                _ => self.waiting.push((request, self.files.clone())),
            }
        }
    }

    fn answer(&mut self, session: &mut Session, choice: &Choice) {
        if self.waiting.is_empty() {
            return;
        }
        let (request, files) = self.waiting.remove(choice.which.index(self.waiting.len()));
        let result = if choice.fails {
            Err(Problem::Outdated)
        } else {
            Ok(self.result(&request.call, &files, choice))
        };
        if let (Call::Save { file, .. }, Ok(_)) = (&request.call, &result) {
            self.disk.insert(*file, files[file].1.to_string());
        }
        session.reply(request.id, result);
        self.read(&mut session.calls);
    }

    fn result(&mut self, call: &Call, files: &Files, choice: &Choice) -> Answer {
        let two = |text: &Text| {
            let mut places = choice.places[..2].iter().map(|place| place.index(text.len() + 1));
            let (one, other) = (places.next().unwrap(), places.next().unwrap());
            one.min(other)..one.max(other)
        };
        let change = |text: &Text| {
            let range = two(text);
            let last = Edit::new(text.len()..text.len(), "b");
            Change::new(vec![Edit::new(range, choice.new.as_str()), last]).unwrap()
        };
        let path = PATHS[choice.places[2].index(PATHS.len())];
        let text_of = |path: &str| {
            let open = files.values().find(|(other, _)| *other == path);
            open.map_or_else(|| Text::from(DISK), |(_, text)| text.clone())
        };
        match call {
            Call::Open { path } => {
                let path = PATHS.into_iter().find(|other| other == path).unwrap();
                self.opened += 1;
                let file = FileId(self.opened);
                self.files.insert(file, (path, Text::from(DISK)));
                self.disk.insert(file, DISK.into());
                Answer::Opened { file, path: path.into(), text: DISK.into() }
            }
            Call::Complete { position, .. } => {
                let start = position - choice.places[0].index(position + 1).min(2);
                let entry = |filter: &str, text: &str| Entry {
                    label: filter.into(),
                    detail: String::new(),
                    filter: filter.into(),
                    range: start..*position,
                    text: text.into(),
                    stops: vec![1..2, 3..3],
                };
                let entries = vec![entry("ab", "a(b)"), entry("ba", ""), entry("bb", "bb")];
                Answer::Entries { list: 1, entries }
            }
            Call::Define { .. } => {
                let position = choice.places[0].index(text_of(path).len() + 1);
                Answer::Spots(vec![Spot { path: path.into(), position }])
            }
            Call::References { .. } => {
                let position = choice.places[0].index(text_of(path).len() + 1);
                let found = |path: &str, position| {
                    let spot = Spot { path: path.into(), position };
                    Reference { spot, line: 0, text: "a".into() }
                };
                Answer::References(vec![found("/a.rs", 0), found(path, position)])
            }
            Call::Symbols { .. } | Call::ProjectSymbols { .. } => {
                let position = choice.places[0].index(text_of(path).len() + 1);
                let symbol = |name: &str, path: &str, position| Symbol {
                    name: name.into(),
                    kind: "type".into(),
                    container: choice.new.replace('\n', ""),
                    spot: Spot { path: path.into(), position },
                    line: 0,
                };
                let symbols = vec![symbol("ab", "/a.rs", 0), symbol("a", path, position)];
                Answer::Symbols { root: "/".into(), symbols }
            }
            Call::Search { .. } => found(text_of),
            Call::SyntaxNodes { file, positions } => {
                let nodes = vec![two(&files[file].1), 0..files[file].1.len()];
                Answer::SyntaxNodes(vec![nodes; positions.len()])
            }
            Call::Describe { .. } => {
                let passage =
                    |form| Passage { text: choice.new.clone(), form, names: vec![0..2, 5..9] };
                let text = [Form::Heading, Form::Text, Form::Code].map(passage).to_vec();
                Answer::Description { title: "a".into(), text }
            }
            Call::Color { code, .. } => {
                let span = Span { start: 0, end: 2, kind: Kind::Keyword };
                Answer::Colors(vec![vec![vec![span]; 2]; code.len()])
            }
            Call::Actions { .. } => {
                let action = |entry, title: &str| {
                    let id = ActionId { server: 0, list: 1, entry };
                    Action { id, title: title.into(), kind: ActionKind::Fix }
                };
                Answer::Actions(vec![action(0, "a"), action(1, "b")])
            }
            Call::Signature { .. } => {
                let parameter = two(&Text::from(DISK));
                Answer::Signature(Some(Signature { label: DISK.into(), parameter }))
            }
            Call::Rename { .. } | Call::Act { .. } => {
                let change =
                    |path: &str| FileChange { path: path.into(), change: change(&text_of(path)) };
                Answer::Changes(vec![change(path), change("/a.rs")])
            }
            Call::Format { file, imports: true } if choice.new.is_empty() => {
                Answer::Imports(change(&files[file].1))
            }
            Call::Import { file, .. } | Call::Format { file, .. } => {
                Answer::Change(change(&files[file].1))
            }
            _ => Answer::Done,
        }
    }
}

/// Returns the lines with an `a` in all files.
fn found(text_of: impl Fn(&str) -> Text) -> Answer {
    let file = |path: &str| {
        let text = text_of(path).to_string();
        let mut start = 0;
        let mut part = |(line, text): (usize, &str)| {
            let matches = text.match_indices('a').map(|(at, _)| at..at + 1).collect();
            let part = FoundPart { line, start, text: text.into(), matches, is_piece: [false; 2] };
            start += text.len() + 1;
            (!part.matches.is_empty()).then_some(part)
        };
        let parts = text.split('\n').enumerate().filter_map(&mut part).collect();
        FoundFile { path: path[1..].into(), parts }
    };
    let files = PATHS.map(file).into_iter().filter(|file| !file.parts.is_empty());
    Answer::Found { root: "/".into(), files: files.collect(), is_cut: false }
}

#[derive(Clone, Debug)]
enum Step {
    Press(&'static str),
    Answer(Choice),
    GiveUp,
    Rest,
}

fn step() -> impl Strategy<Value = Step> {
    prop_oneof![
        6 => prop::sample::select(&KEYS[..]).prop_map(Step::Press),
        3 => choice().prop_map(Step::Answer),
        1 => Just(Step::GiveUp),
        1 => Just(Step::Rest),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig {
        cases: 300,
        failure_persistence: None,
        ..ProptestConfig::default()
    })]

    #[test]
    fn late_answers_keep_the_texts_equal(steps in prop::collection::vec(step(), 1..80)) {
        let mut session = Session::with(DISK);
        session.calls.clear();
        let language = Language { name: "A".into(), ..Language::default() };
        session.editor.hear(Event::Language { file: FileId(0), language: Some(language) });
        let mut host = Host::default();
        host.files.insert(FileId(0), ("/a.rs", Text::from(DISK)));
        host.disk.insert(FileId(0), DISK.into());
        for step in steps {
            match step {
                Step::Press(keys) => session.press(keys),
                Step::Answer(choice) => host.answer(&mut session, &choice),
                Step::GiveUp => {
                    for (request, _) in &host.waiting {
                        let effects = session.editor.give_up(request.id);
                        session.take(effects);
                    }
                }
                Step::Rest => {
                    if let Some(here) = session.editor.resting() {
                        let effects = session.editor.describe(here);
                        session.take(effects);
                    }
                }
            }
            host.read(&mut session.calls);
            session.editor.screen(9, 30);
        }
        for _ in 0..=PATHS.len() {
            session.press("ESC C-x b RET");
            host.read(&mut session.calls);
            let name = session.editor.name();
            if name.is_empty() || name == "*search*" {
                continue;
            }
            let is_saved = !session.editor.is_modified();
            let mut texts = host.files.iter().filter(|(_, (path, _))| path.ends_with(name));
            let text = session.text();
            let is_same = |(file, (_, copy)): (&FileId, &(_, Text))| {
                copy.to_string() == text && (!is_saved || host.disk[file] == text)
            };
            prop_assert!(texts.any(is_same), "{} {:?} {}", name, text, is_saved);
        }
    }
}
