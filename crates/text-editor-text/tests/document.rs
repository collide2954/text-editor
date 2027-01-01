use proptest::prelude::*;
use text_editor_text::{Change, Document, Edit, Lock, Motion, Selection, Selections, Text, joined};

fn document(text: &str, selections: &[(usize, usize)]) -> Document {
    let mut document = Document::new(Text::from(text));
    let list = selections.iter().map(|&(anchor, head)| Selection { anchor, head }).collect();
    document.select(&Selections::new(list));
    document
}

fn heads(document: &Document) -> Vec<usize> {
    document.selections().iter().map(|selection| selection.head).collect()
}

#[test]
fn typing_happens_at_each_cursor() {
    let mut document = document("a\nb\nc", &[(0, 0), (2, 2), (4, 4)]);
    document.insert("- ");
    assert_eq!(document.text().to_string(), "- a\n- b\n- c");
    assert_eq!(heads(&document), [2, 6, 10]);
}

#[test]
fn typing_replaces_a_selection() {
    let mut document = document("one two", &[(7, 4)]);
    document.insert("2");
    assert_eq!(document.text().to_string(), "one 2");
    assert_eq!(heads(&document), [5]);
}

#[test]
fn cursors_that_meet_become_one() {
    let mut document = document("ab", &[(1, 1), (2, 2)]);
    document.delete_backward();
    assert_eq!(document.text().to_string(), "");
    assert_eq!(heads(&document), [0]);
}

#[test]
fn a_cursor_takes_its_word_beside_a_selection() {
    let mut document = document("one two three", &[(1, 1), (5, 6), (7, 7)]);
    document.delete_word_backward();
    assert_eq!(document.text().to_string(), "ne  three");
    assert_eq!(heads(&document), [0, 3]);
    document.undo();
    assert_eq!(document.text().to_string(), "one two three");
}

#[test]
fn a_burst_of_typing_is_one_step_of_undo() {
    let mut document = document("", &[(0, 0)]);
    document.insert("a");
    document.insert("b");
    document.end_step();
    document.insert("c");
    document.undo();
    assert_eq!(document.text().to_string(), "ab");
    document.undo();
    assert_eq!(document.text().to_string(), "");
    document.redo();
    document.redo();
    assert_eq!(document.text().to_string(), "abc");
    assert_eq!(document.redo(), Vec::new());
}

/// Undoes everything and returns the text after each undo.
fn undone(document: &mut Document) -> Vec<String> {
    std::iter::from_fn(|| (!document.undo().is_empty()).then(|| document.text().to_string()))
        .collect()
}

fn write(document: &mut Document, text: &str) {
    for character in text.chars() {
        document.insert(character.encode_utf8(&mut [0; 4]));
    }
}

#[test]
fn each_typed_word_and_line_is_one_step_of_undo() {
    let mut document = document("", &[(0, 0)]);
    write(&mut document, "one  two, 3\n\n  four");
    let texts =
        ["one  two, 3\n\n  ", "one  two, 3\n\n", "one  two, 3\n", "one  two, ", "one  ", ""];
    assert_eq!(undone(&mut document), texts);
}

#[test]
fn each_word_of_a_run_of_deletions_is_one_step_of_undo() {
    let mut backward = document("one two  3", &[(10, 10)]);
    for _ in 0..10 {
        backward.delete_backward();
    }
    assert_eq!(undone(&mut backward), ["one", "one two", "one two  3"]);
    let mut forward = document("one two\n3", &[(0, 0)]);
    for _ in 0..9 {
        forward.delete_forward();
    }
    assert_eq!(undone(&mut forward), ["3", "two\n3", "one two\n3"]);
    let mut words = document("one two 3", &[(9, 9)]);
    words.delete_word_backward();
    words.delete_word_backward();
    assert_eq!(undone(&mut words), ["one two ", "one two 3"]);
}

#[test]
fn a_change_from_typing_to_deletion_starts_a_step() {
    let mut document = document("", &[(0, 0)]);
    write(&mut document, "abc");
    document.delete_backward();
    document.delete_backward();
    write(&mut document, "de");
    assert_eq!(undone(&mut document), ["a", "abc", ""]);
}

#[test]
fn a_deleted_selection_is_one_step_of_undo() {
    let mut document = document("one two", &[(4, 7)]);
    document.delete_backward();
    document.delete_backward();
    assert_eq!(undone(&mut document), ["one ", "one two"]);
}

#[test]
fn the_text_of_a_saved_step_counts_as_saved() {
    let mut document = document("a", &[(1, 1)]);
    assert!(document.is_saved());
    document.insert("b");
    assert!(!document.is_saved());
    let step = document.seal_step();
    document.insert("c");
    document.set_saved(Some(step));
    assert!(!document.is_saved());
    document.undo();
    assert!(document.is_saved());
    document.undo();
    assert!(!document.is_saved());
    document.insert("b");
    assert!(!document.is_saved(), "another step can have the same text");
    document.undo();
    document.redo_branch(0);
    assert!(document.is_saved());
    document.set_saved(None);
    assert!(!document.is_saved());
}

#[test]
fn no_change_joins_a_sealed_step() {
    let mut document = document("", &[(0, 0)]);
    document.insert("a");
    let step = document.seal_step();
    let change = Change::new(vec![Edit::new(0..0, "b")]).unwrap();
    document.change(&change, Some(step));
    assert_ne!(document.step(), step);
    assert_eq!(undone(&mut document), ["a", ""]);
}

#[test]
fn a_move_ends_the_step() {
    let mut document = document("", &[(0, 0)]);
    document.insert("a");
    document.move_to(Motion::LineStart, false);
    document.insert("b");
    document.undo();
    assert_eq!(document.text().to_string(), "a");
}

#[test]
fn undo_keeps_the_branch_that_a_new_edit_leaves() {
    let mut document = document("", &[(0, 0)]);
    document.insert("first");
    document.undo();
    document.insert("second");
    document.undo();
    assert_eq!(document.branches(), 2);
    document.redo_branch(0);
    assert_eq!(document.text().to_string(), "first");
    document.undo();
    document.redo();
    assert_eq!(document.text().to_string(), "first");
}

#[test]
fn undo_brings_the_selection_back() {
    let mut document = document("one two", &[(4, 7)]);
    document.insert("x");
    document.undo();
    assert_eq!(document.selections().primary(), Selection { anchor: 4, head: 7 });
}

#[test]
fn up_and_down_remember_the_column() {
    let mut document = document("long line\nab\nlong line", &[(7, 7)]);
    document.move_to(Motion::Down, false);
    assert_eq!(heads(&document), [12]);
    document.move_to(Motion::Down, false);
    assert_eq!(heads(&document), [20]);
    document.move_to(Motion::Up, true);
    assert_eq!(document.selections().primary(), Selection { anchor: 20, head: 12 });
}

#[test]
fn up_and_down_count_an_emoji_of_several_characters_once() {
    for (column, places) in [(0, [4, 10]), (1, [5, 11]), (2, [8, 12]), (3, [9, 13])] {
        let mut document = document("abc\nx👩‍🚀y\nabc", &[(column, column)]);
        for place in places {
            document.move_to(Motion::Down, false);
            assert_eq!(heads(&document), [place], "{column}");
        }
    }
}

#[test]
fn the_start_of_a_line_is_its_first_letter_and_then_its_edge() {
    let mut document = document("    let", &[(7, 7)]);
    document.move_to(Motion::LineStart, false);
    assert_eq!(heads(&document), [4]);
    document.move_to(Motion::LineStart, false);
    assert_eq!(heads(&document), [0]);
}

#[test]
fn a_cut_without_a_selection_takes_the_line() {
    let mut document = document("one\ntwo\nthree", &[(5, 5)]);
    let (text, _) = document.cut();
    assert_eq!(text, ["two\n"]);
    assert_eq!(document.text().to_string(), "one\nthree");
}

#[test]
fn a_kill_takes_the_rest_of_the_line_and_then_its_end() {
    let mut document = document("one\ntwo", &[(1, 1)]);
    assert_eq!(document.kill_line().0, ["ne"]);
    assert_eq!(document.kill_line().0, ["\n"]);
    assert_eq!(document.text().to_string(), "otwo");
}

#[test]
fn each_edit_returns_the_change_that_repeats_it_elsewhere() {
    let mut document = document("ab", &[(1, 1)]);
    let mut copy = Text::from("ab");
    let mut changes = vec![document.insert("x"), document.delete_backward()];
    changes.extend(document.undo());
    for change in changes {
        change.apply(&mut copy).unwrap();
    }
    assert_eq!(copy.to_string(), document.text().to_string());
}

proptest! {
    #[test]
    fn enough_undo_always_reaches_the_first_text(
        typed in prop::collection::vec(("[a-z\n]{0,4}", any::<bool>()), 0..12),
    ) {
        let mut document = document("start\nhere", &[(0, 0), (6, 8)]);
        for (text, ends) in &typed {
            if text.is_empty() { document.delete_backward(); } else { document.insert(text); }
            if *ends { document.end_step(); }
        }
        let last = document.text().to_string();
        let mut steps = 0;
        while !document.undo().is_empty() { steps += 1; }
        prop_assert_eq!(document.text().to_string(), "start\nhere");
        for _ in 0..steps { document.redo(); }
        prop_assert_eq!(document.text().to_string(), last);
    }
}

#[test]
fn a_change_from_elsewhere_keeps_the_selections() {
    let mut document = document("one two", &[(4, 7)]);
    let change = Change::new(vec![Edit::new(0..3, "1"), Edit::new(7..7, "!")]).unwrap();
    assert_eq!(document.change(&change, None), change);
    assert_eq!(document.text().to_string(), "1 two!");
    assert_eq!(document.selections().primary(), Selection { anchor: 2, head: 5 });
    document.undo();
    assert_eq!(document.selections().primary(), Selection { anchor: 4, head: 7 });
}

#[test]
fn a_change_from_elsewhere_can_join_the_last_step() {
    let mut document = document("", &[(0, 0)]);
    document.insert("a");
    let step = document.step();
    document.move_to(Motion::Start, false);
    let change = Change::new(vec![Edit::new(1..1, "b")]).unwrap();
    document.change(&change, Some(step));
    document.insert("c");
    assert_eq!(document.text().to_string(), "cab");
    document.undo();
    assert_eq!(document.text().to_string(), "ab");
    document.undo();
    assert_eq!(document.text().to_string(), "");
}

#[test]
fn a_change_does_not_join_a_step_that_another_one_followed() {
    let mut document = document("", &[(0, 0)]);
    document.insert("a");
    let step = document.step();
    document.end_step();
    document.insert("b");
    document.undo();
    assert!(document.has_step(step));
    let change = Change::new(vec![Edit::new(0..0, "c")]).unwrap();
    document.change(&change, Some(step));
    assert_eq!(document.text().to_string(), "ca");
    document.undo();
    assert_eq!(document.text().to_string(), "a");
    document.redo_branch(0);
    assert_eq!(document.text().to_string(), "ab");
    document.undo();
    document.undo();
    assert!(!document.has_step(step));
}

#[test]
fn a_change_outside_the_text_does_nothing() {
    let mut document = document("a", &[(0, 0)]);
    let change = Change::new(vec![Edit::new(1..3, "b")]).unwrap();
    assert!(document.change(&change, None).is_empty());
    assert_eq!(document.text().to_string(), "a");
}

#[test]
fn a_load_keeps_the_cursors_and_forgets_the_undo() {
    let mut document = document("b\nd", &[(1, 1), (2, 3)]);
    document.insert("!");
    document.undo();
    let change = Change::new(vec![Edit::new(0..0, "a\n"), Edit::new(2..2, "c\n")]).unwrap();
    document.load(Text::from("a\nb\nc\nd"), &change);
    assert_eq!(document.text().to_string(), "a\nb\nc\nd");
    let selections: Vec<_> = document.selections().iter().collect();
    assert_eq!(selections, [Selection::cursor(3), Selection { anchor: 6, head: 7 }]);
    assert_eq!(document.step(), 0);
    assert_eq!(document.undo(), Vec::new());
    assert_eq!(document.redo(), Vec::new());
}

#[test]
fn a_load_keeps_a_cursor_before_text_inserted_at_it() {
    let mut document = document("b\nc", &[(0, 0), (2, 2)]);
    let change = Change::new(vec![Edit::new(0..0, "a\n"), Edit::new(2..2, "bb\n")]).unwrap();
    document.load(Text::from("a\nb\nbb\nc"), &change);
    assert_eq!(heads(&document), [0, 4]);
}

#[test]
fn a_load_never_leaves_a_cursor_outside_the_text() {
    let mut document = document("one two", &[(7, 7)]);
    document.load(Text::from("one"), &Change::default());
    assert_eq!(heads(&document), [3]);
}

#[test]
fn a_locked_document_refuses_each_edit_but_not_a_load() {
    let edits: [fn(&mut Document) -> Change; 8] = [
        |document| document.insert("x"),
        Document::delete_backward,
        Document::delete_forward,
        Document::delete_word_backward,
        Document::delete_word_forward,
        |document| document.cut().1,
        |document| document.kill_line().1,
        |document| document.change(&Change::new(vec![Edit::new(0..1, "x")]).unwrap(), None),
    ];
    let mut document = document("one\ntwo", &[(1, 1), (4, 6)]);
    let selections = document.selections().clone();
    document.set_lock(Lock::All);
    for edit in edits {
        assert!(edit(&mut document).is_empty());
        assert_eq!(document.text().to_string(), "one\ntwo");
        assert_eq!(*document.selections(), selections);
    }
    document.load(Text::from("new"), &Change::default());
    assert_eq!(document.text().to_string(), "new");
    assert!(document.insert("x").is_empty());
    document.set_lock(Lock::Open);
    assert!(!document.insert("x").is_empty());
}

#[test]
fn locked_lines_refuse_each_edit_of_a_line_break() {
    type Case = (fn(&mut Document) -> Change, [usize; 3]);
    let cases: [Case; 7] = [
        (Document::delete_backward, [1, 4, 9]),
        (Document::delete_forward, [1, 7, 9]),
        (|document| document.kill_line().1, [1, 7, 9]),
        (|document| document.cut().1, [1, 5, 9]),
        (|document| document.insert("a\nb"), [1, 5, 9]),
        (|document| document.insert("\n"), [1, 5, 9]),
        (
            |document| document.change(&Change::new(vec![Edit::new(2..5, "\n")]).unwrap(), None),
            [1, 5, 9],
        ),
    ];
    for (edit, [first, second, third]) in cases {
        let cursors = [(first, first), (second, second), (third, third)];
        for cursors in [&cursors[1..2], &cursors[..]] {
            let mut document = document("one\ntwo\nthree", cursors);
            document.set_lock(Lock::Lines { from: 0 });
            assert!(edit(&mut document).is_empty());
            assert_eq!(document.text().to_string(), "one\ntwo\nthree");
        }
    }
}

#[test]
fn each_cursor_gets_its_own_text_back() {
    let mut document = document("a1\nb22\n\nc3", &[(0, 0), (3, 3), (8, 8)]);
    let (pieces, _) = document.kill_line();
    assert_eq!(pieces, ["a1", "b22", "c3"]);
    assert_eq!(joined(&pieces), "a1\nb22\nc3");
    assert_eq!(document.text().to_string(), "\n\n\n");
    document.insert_each(&pieces);
    assert_eq!(document.text().to_string(), "a1\nb22\n\nc3");
    document.undo();
    assert_eq!(document.text().to_string(), "\n\n\n");
    // Complete lines have their own line ends, and a cursor without a text adds nothing.
    let lines = ["one\n", "", "two\n"].map(str::to_owned);
    assert_eq!(joined(&lines), "one\ntwo\n");
}

#[test]
fn a_refused_cut_or_kill_returns_no_text() {
    for lock in [Lock::Lines { from: 0 }, Lock::All] {
        let mut document = document("one\ntwo", &[(3, 3)]);
        document.set_lock(lock);
        assert_eq!(document.cut(), (Vec::new(), Change::default()));
        assert_eq!(document.kill_line(), (Vec::new(), Change::default()));
    }
}

#[test]
fn a_locked_start_refuses_each_edit_before_its_end() {
    let refused: [fn(&mut Document) -> Change; 3] =
        [Document::delete_backward, Document::delete_word_backward, |document| {
            document.change(&Change::new(vec![Edit::new(3..5, "")]).unwrap(), None)
        }];
    for edit in refused {
        let mut document = document("one\ntwo", &[(4, 4)]);
        document.set_lock(Lock::Before(4));
        assert!(edit(&mut document).is_empty());
        assert_eq!(document.text().to_string(), "one\ntwo");
    }
    let mut document = document("one\ntwo", &[(4, 4)]);
    document.set_lock(Lock::Before(4));
    document.insert("a\nb ");
    document.delete_backward();
    assert_eq!(document.text().to_string(), "one\na\nbtwo");
    while !document.undo().is_empty() {}
    assert_eq!(document.text().to_string(), "one\ntwo");
    assert_eq!(document.cut().0, ["two"]);
}

#[test]
fn locked_lines_can_change_and_undo() {
    let mut document = document("one\ntwo", &[(3, 3), (7, 7)]);
    document.set_lock(Lock::Lines { from: 0 });
    document.insert("!");
    assert_eq!(document.text().to_string(), "one!\ntwo!");
    document.undo();
    assert_eq!(document.text().to_string(), "one\ntwo");
    document.redo();
    assert_eq!(document.text().to_string(), "one!\ntwo!");
}

#[test]
fn lines_before_the_first_free_one_stay() {
    let mut document = document("one\ntwo", &[(1, 1)]);
    document.set_lock(Lock::Lines { from: 1 });
    assert!(document.insert("x").is_empty());
    document.select(&Selections::new(vec![Selection::cursor(4)]));
    assert!(document.delete_backward().is_empty());
    assert!(!document.insert("x").is_empty());
    assert_eq!(document.text().to_string(), "one\nxtwo");
}

proptest! {
    #[test]
    fn locked_lines_keep_their_number(
        steps in prop::collection::vec(
            (0..9, "[a-z \n]{0,3}", prop::collection::vec((0_usize..16, 0_usize..16), 1..4)),
            0..20,
        ),
    ) {
        let mut document = document("one\ntwo\n\nthree", &[(0, 0)]);
        document.set_lock(Lock::Lines { from: 0 });
        for (edit, text, selections) in steps {
            let list = selections.into_iter().map(|(anchor, head)| Selection { anchor, head });
            document.select(&Selections::new(list.collect()));
            match edit {
                0 => drop(document.delete_backward()),
                1 => drop(document.delete_forward()),
                2 => drop(document.delete_word_backward()),
                3 => drop(document.delete_word_forward()),
                4 => drop(document.cut()),
                5 => drop(document.kill_line()),
                6 => drop(document.undo()),
                7 => drop(document.redo()),
                _ => drop(document.insert(&text)),
            }
            prop_assert_eq!(document.text().line_count(), 4);
        }
    }
}

proptest! {
    #[test]
    fn a_new_start_keeps_the_undo_tree(
        steps in prop::collection::vec(("[a-z\n]{0,4}", 0..9_usize, "[a-z\n]{0,6}", 0..3), 0..14),
    ) {
        let mut start = "one\n".to_owned();
        let mut document = document("one\nhere", &[(4, 4)]);
        let length = |text: &str| text.chars().count();
        for (typed, at, new, kind) in steps {
            match kind {
                0 => {
                    let position = (length(&start) + at).min(document.text().len());
                    document.select(&Selections::new(vec![Selection::cursor(position)]));
                    document.insert(&typed);
                }
                1 => {
                    document.undo();
                }
                _ => {
                    let end = length(&start);
                    let whole = document.text().to_string();
                    let change = Change::new(vec![Edit::new(0..end, new.as_str())]).unwrap();
                    document.replace_start(end, &new, &change);
                    prop_assert_eq!(document.text().to_string(), whole.replacen(&start, &new, 1));
                    start = new;
                }
            }
        }
        let last = document.text().to_string();
        let mut count = 0;
        while !document.undo().is_empty() {
            count += 1;
        }
        prop_assert_eq!(document.text().to_string(), format!("{start}here"));
        for _ in 0..count {
            document.redo();
        }
        prop_assert_eq!(document.text().to_string(), last);
    }
}
