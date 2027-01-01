//! The entries of the undo tree for the journal.
#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

use proptest::prelude::*;
use text_editor_text::{Document, Entries, Entry, Motion, Selection, Selections, Shared, Text};

/// A journal as its writer stores it.
#[derive(Clone, Default)]
struct Journal {
    text: Text,
    entries: Vec<Entry>,
}

impl Journal {
    /// Adds the new entries of a document. Each entry passes through the format of the file.
    fn follow(&mut self, document: &mut Document) {
        let new = match document.take_entries() {
            Some(Entries::Whole(text, entries)) => {
                *self = Self { text, entries: Vec::new() };
                entries
            }
            Some(Entries::More(entries)) => entries,
            None => return,
        };
        let bytes = new.iter().map(|entry| postcard::to_stdvec(entry).unwrap());
        self.entries.extend(bytes.map(|bytes| postcard::from_bytes::<Entry>(&bytes).unwrap()));
    }

    fn document(&self) -> Document {
        let mut document = Document::new(self.text.clone());
        for entry in self.entries.clone() {
            document.repeat(entry).unwrap();
        }
        document
    }
}

fn text(document: &Document) -> String {
    document.text().to_string()
}

fn cursors(document: &Document) -> Vec<Selection> {
    document.selections().iter().collect()
}

#[test]
fn a_document_without_changes_has_no_entries() {
    let mut document = Document::new(Text::from("one"));
    document.move_to(Motion::End, false);
    assert_eq!(document.take_entries(), None);
}

#[test]
fn a_journal_brings_the_text_the_cursor_and_the_undo_steps_back() {
    let mut document = Document::new(Text::from("one"));
    let mut journal = Journal::default();
    document.move_to(Motion::End, false);
    for typed in [" ", "t", "w", "o", " ", "t", "h", "r", "e", "e"] {
        document.insert(typed);
        journal.follow(&mut document);
    }
    let mut again = journal.document();
    assert_eq!(text(&again), "one two three");
    assert_eq!(cursors(&again), [Selection::cursor(13)]);
    assert!(!again.is_saved());
    again.undo();
    assert_eq!(text(&again), "one two ");
    again.undo();
    assert_eq!(text(&again), "one ");
    again.redo();
    again.redo();
    assert_eq!(text(&again), "one two three");
}

#[test]
fn only_the_first_entries_have_the_text() {
    let mut document = Document::new(Text::from("one"));
    document.insert("a");
    assert!(
        matches!(document.take_entries(), Some(Entries::Whole(text, _)) if text == "one".into())
    );
    assert_eq!(document.take_entries(), None);
    document.insert("b");
    assert!(matches!(document.take_entries(), Some(Entries::More(new)) if new.len() == 1));
    document.stop_entries();
    assert!(
        matches!(document.take_entries(), Some(Entries::Whole(text, _)) if text == "one".into())
    );
}

#[test]
fn a_journal_goes_on_after_a_restart() {
    let mut document = Document::new(Text::from("one"));
    let mut journal = Journal::default();
    document.insert("a");
    journal.follow(&mut document);
    let mut again = journal.document();
    again.keep_entries();
    again.insert("b");
    assert!(matches!(again.take_entries(), Some(Entries::More(new)) if new.len() == 1));
    // The new character is a step of its own.
    again.undo();
    assert_eq!(text(&again), "aone");
}

#[test]
fn the_saved_step_is_part_of_the_journal() {
    let mut document = Document::new(Text::from("one"));
    let mut journal = Journal::default();
    document.insert("a");
    let step = document.seal_step();
    document.set_saved(Some(step));
    journal.follow(&mut document);
    assert!(journal.document().is_saved());
    document.insert("b");
    journal.follow(&mut document);
    let again = journal.document();
    assert!(!again.is_saved());
    assert_eq!(again.text_of(again.saved().unwrap()).to_string(), "aone");
}

#[test]
fn any_step_can_be_reached() {
    let mut document = Document::new(Text::from(""));
    for (typed, back) in [("a", 1), ("b", 1), ("c", 0), ("d", 2), ("e", 0)] {
        document.insert(typed);
        document.end_step();
        for _ in 0..back {
            document.undo();
        }
    }
    // Steps 1, 2, 3 and 5 are children of the root, and step 4 follows step 3.
    let texts: Vec<_> = (0..6).map(|step| document.text_of(step).to_string()).collect();
    assert_eq!(texts, ["", "a", "b", "c", "cd", "e"]);
    document.go_to(4);
    assert_eq!((text(&document), document.step()), ("cd".into(), 4));
    assert_eq!(document.go_to(9), []);
    assert_eq!(document.step(), 4);
}

#[test]
fn a_shared_change_is_found_again_after_old_steps_are_forgotten() {
    let mut document = Document::new(Text::from(""));
    let insert = |document: &mut Document| {
        document.insert("line\n");
        document.end_step();
    };
    (0..10).for_each(|_| insert(&mut document));
    let shared = Shared { change: 7, count: 2, own: 0, names: vec!["a".into(), "b".into()] };
    document.share_step(10, shared.clone());
    insert(&mut document);
    document.forget_old_steps(90);
    assert_eq!(document.steps_of(7), Some(([0, 1], &shared)));
    assert_eq!(document.shared_from(1), None);
    document.undo();
    assert_eq!(document.shared_from(2), None);
    assert_eq!(document.shared_from(0), Some(&shared));
    document.undo();
    assert_eq!(document.shared_from(1), Some(&shared));
    assert_eq!(document.steps_of(8), None);
}

#[test]
fn old_steps_are_forgotten() {
    let mut document = Document::new(Text::from(""));
    for number in 0..100 {
        document.insert(&format!("{number:03}\n"));
        document.end_step();
        if number == 50 {
            document.undo();
        }
    }
    document.set_saved(Some(document.step()));
    let (all, saved) = (text(&document), document.text_of(40).to_string());
    // An entry counts with 44 bytes, so this has room for ten steps.
    document.forget_old_steps(440);
    assert_eq!(text(&document), all);
    assert!(document.is_saved());
    let mut undone = 0;
    while !document.undo().is_empty() {
        undone += 1;
    }
    assert_eq!(undone, 10);
    assert!(text(&document).starts_with(&saved));
    assert!(matches!(document.take_entries(), Some(Entries::Whole(..))));
}

#[test]
fn a_saved_step_that_is_forgotten_is_unknown() {
    let mut document = Document::new(Text::from(""));
    for _ in 0..10 {
        document.insert("line\n");
        document.end_step();
    }
    document.set_saved(Some(2));
    document.forget_old_steps(90);
    assert_eq!(document.saved(), None);
}

#[test]
fn an_entry_that_does_not_fit_is_an_error() {
    let mut long = Document::new(Text::from("a long text"));
    long.move_to(Motion::End, false);
    long.insert("!");
    let Some(Entries::Whole(_, mut entries)) = long.take_entries() else { panic!("no entries") };
    let mut short = Document::new(Text::from("short"));
    assert!(short.repeat(entries.remove(0)).is_err());
    assert_eq!(text(&short), "short");
}

#[derive(Clone, Debug)]
enum Act {
    Insert(String),
    Delete,
    Select(Vec<(usize, usize)>),
    Undo,
    Redo,
    Branch(usize),
    Save,
    Share(u64),
    Follow,
    Restart,
}

fn acts() -> impl Strategy<Value = Vec<Act>> {
    let act = prop_oneof![
        4 => "[a-c \n]{1,3}".prop_map(Act::Insert),
        2 => Just(Act::Delete),
        1 => prop::collection::vec((0..20_usize, 0..20_usize), 1..3).prop_map(Act::Select),
        3 => Just(Act::Undo),
        2 => Just(Act::Redo),
        1 => (0..3_usize).prop_map(Act::Branch),
        1 => Just(Act::Save),
        1 => (0..3_u64).prop_map(Act::Share),
        3 => Just(Act::Follow),
        1 => Just(Act::Restart),
    ];
    prop::collection::vec(act, 0..60)
}

/// Returns the text of each undo step.
fn texts(document: &Document) -> Vec<String> {
    let mut steps = Vec::new();
    let mut other = document.clone();
    while other.step() == steps.len() || !other.go_to(steps.len()).is_empty() {
        steps.push(text(&other));
    }
    steps
}

/// Returns the undo steps of each shared change.
fn shared(document: &Document) -> Vec<Option<([usize; 2], Shared)>> {
    let of = |change| document.steps_of(change).map(|(steps, shared)| (steps, shared.clone()));
    (0..3).map(of).collect()
}

proptest! {
    #[test]
    fn a_journal_always_has_the_same_document(acts in acts()) {
        let mut document = Document::new(Text::from("first\ntext"));
        document.go_to(0);
        let mut journal = Journal::default();
        for act in acts {
            match act {
                Act::Insert(typed) => { document.insert(&typed); }
                Act::Delete => { document.delete_backward(); }
                Act::Select(list) => {
                    let list = list.into_iter().map(|(anchor, head)| Selection { anchor, head });
                    document.select(&Selections::new(list.collect()));
                }
                Act::Undo => { document.undo(); }
                Act::Redo => { document.redo(); }
                Act::Branch(branch) => { document.redo_branch(branch); }
                Act::Save => {
                    let step = document.seal_step();
                    document.set_saved(Some(step));
                }
                Act::Share(change) => {
                    let names = vec!["a".into(), "b".into()];
                    let step = document.seal_step();
                    document.share_step(step, Shared { change, count: 2, own: 1, names });
                }
                Act::Follow => journal.follow(&mut document),
                Act::Restart => {
                    journal.follow(&mut document);
                    if !journal.entries.is_empty() {
                        document = journal.document();
                        document.keep_entries();
                    }
                }
            }
        }
        journal.follow(&mut document);
        if !journal.entries.is_empty() {
            let mut again = journal.document();
            prop_assert_eq!(text(&again), text(&document));
            prop_assert_eq!((again.step(), again.saved()), (document.step(), document.saved()));
            prop_assert_eq!(texts(&again), texts(&document));
            prop_assert_eq!(shared(&again), shared(&document));
            // The whole tree is the same as its parts.
            document.stop_entries();
            journal.follow(&mut document);
            again = journal.document();
            prop_assert_eq!((again.step(), again.saved()), (document.step(), document.saved()));
            prop_assert_eq!(texts(&again), texts(&document));
            prop_assert_eq!(shared(&again), shared(&document));
        }
    }
}
