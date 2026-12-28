#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

use std::ops::Range;

use proptest::prelude::*;
use text_editor_text::{Change, ChangeError, Edit, Side, Text};

fn change(edits: &[(usize, usize, &str)]) -> Change {
    Change::new(edits.iter().map(|&(from, to, text)| Edit::new(from..to, text)).collect()).unwrap()
}

#[test]
fn edits_use_positions_of_the_text_before_the_change() {
    let mut text = Text::from("one two three");
    change(&[(0, 3, "1"), (8, 13, "3")]).apply(&mut text).unwrap();
    assert_eq!(text.to_string(), "1 two 3");
}

#[test]
fn edits_that_overlap_are_refused() {
    let edits = vec![Edit::new(0..4, "a"), Edit::new(3..5, "b")];
    assert_eq!(Change::new(edits), Err(ChangeError::Overlap));
}

#[test]
fn an_edit_past_the_end_leaves_the_text_alone() {
    let mut text = Text::from("abc");
    let result = change(&[(0, 1, "x"), (2, 9, "y")]).apply(&mut text);
    assert_eq!(result, Err(ChangeError::OutOfBounds));
    assert_eq!(text.to_string(), "abc");
}

#[test]
fn a_change_from_outside_is_checked_too() {
    let bad = postcard::to_allocvec(&vec![Edit::new(0..4, "a"), Edit::new(3..5, "b")]).unwrap();
    assert!(postcard::from_bytes::<Change>(&bad).is_err());
    let good = change(&[(1, 2, "é")]);
    let bytes = postcard::to_allocvec(&good).unwrap();
    assert_eq!(postcard::from_bytes::<Change>(&bytes).unwrap(), good);
}

#[test]
fn a_position_moves_with_the_text_around_it() {
    let insert = change(&[(3, 3, "xx")]);
    assert_eq!(insert.map(2, Side::After), 2);
    assert_eq!(insert.map(3, Side::Before), 3);
    assert_eq!(insert.map(3, Side::After), 5);
    assert_eq!(insert.map(4, Side::Before), 6);

    let replace = change(&[(2, 6, "z")]);
    assert_eq!(replace.map(2, Side::After), 2);
    assert_eq!(replace.map(4, Side::Before), 2);
    assert_eq!(replace.map(4, Side::After), 3);
    assert_eq!(replace.map(6, Side::Before), 3);
    assert_eq!(replace.map(7, Side::Before), 4);
}

fn text_and_edits() -> impl Strategy<Value = (String, Vec<(usize, usize, String)>)> {
    "[a-zé🦀\n]{0,40}".prop_flat_map(|text| {
        let length = text.chars().count();
        let edits = prop::collection::vec((0..=length, 0..=length, "[a-zß\n]{0,5}"), 0..5);
        (Just(text), edits)
    })
}

/// Moves a position past one edit after the other.
fn walk(change: &Change, position: usize, side: Side) -> usize {
    let (mut added, mut removed) = (0, 0);
    for edit in change.edits() {
        let Range { start, end } = edit.range;
        let stays = side == Side::Before || start < end && position == start;
        if position < start {
            break;
        }
        if position < end || position == start && stays {
            return start + added - removed + if stays { 0 } else { edit.text.chars().count() };
        }
        added += edit.text.chars().count();
        removed += end - start;
    }
    position + added - removed
}

proptest! {
    /// The result is the same as that of a walk over all edits.
    #[test]
    fn a_position_moves_past_each_edit((before, edits) in text_and_edits(), at in 0..60_usize) {
        let edits = edits.iter().map(|(a, b, text)| Edit::new(*a.min(b)..*a.max(b), text));
        let change = Change::new(edits.collect());
        let Ok(change) = change else { return Ok(()) };
        let at = at.min(before.chars().count());
        for side in [Side::Before, Side::After] {
            prop_assert_eq!(change.map(at, side), walk(&change, at, side), "{:?} {:?}", side, change);
        }
    }

    #[test]
    fn the_inverse_brings_the_text_back((before, edits) in text_and_edits()) {
        let edits = edits
            .into_iter()
            .map(|(a, b, text)| Edit::new(a.min(b)..a.max(b), text))
            .collect();
        if let Ok(change) = Change::new(edits) {
            let mut text = Text::from(before.as_str());
            let inverse = change.apply(&mut text).unwrap();
            inverse.apply(&mut text).unwrap();
            prop_assert_eq!(text.to_string(), before);
        }
    }
}

#[test]
fn many_positions_move_past_many_edits() {
    const COUNT: usize = 300_000;
    let edits = (0..COUNT).map(|at| Edit::new(2 * at..2 * at + 1, "ab"));
    let change = Change::new(edits.collect()).unwrap();
    // With a walk over the edits for each position, this would take minutes.
    assert!((0..COUNT).all(|at| change.map(2 * at + 1, Side::After) == 3 * at + 2));
}
