#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

use proptest::prelude::*;
use text_editor_text::{Change, Document, Edit, Lock, Parts, Selections, Text};

fn change(edits: &[(usize, usize, &str)]) -> Change {
    Change::new(edits.iter().map(|&(from, to, text)| Edit::new(from..to, text)).collect()).unwrap()
}

fn followed(parts: &Parts, edits: &[(usize, usize, &str)]) -> Vec<(usize, usize)> {
    let mut parts = parts.clone();
    parts.follow(&change(edits));
    parts.ranges().iter().map(|part| (part.start, part.end)).collect()
}

#[test]
fn a_part_has_its_ends_and_the_text_inserted_there() {
    let parts = Parts::new(vec![2..5, 7..7]);
    assert_eq!(parts.find(&(2..5)), Some(0));
    assert_eq!(parts.find(&(5..5)), Some(0));
    assert_eq!(parts.find(&(7..7)), Some(1));
    assert_eq!(parts.find(&(4..6)), None);
    assert_eq!(parts.find(&(6..6)), None);
    assert_eq!(followed(&parts, &[(2, 2, "ab"), (5, 5, "c"), (7, 7, "d")]), [(2, 8), (10, 11)]);
}

#[test]
fn a_deletion_over_two_parts_gives_its_new_text_to_the_first() {
    let parts = Parts::new(vec![2..5, 7..9]);
    assert_eq!(followed(&parts, &[(4, 8, "new")]), [(2, 7), (7, 8)]);
    assert_eq!(followed(&parts, &[(0, 9, "")]), [(0, 0), (0, 0)]);
}

#[test]
fn the_text_outside_the_parts_is_locked() {
    let mut document = Document::new(Text::from("name\none\nname\ntwo"));
    document.set_lock(Lock::Outside(Parts::new(vec![5..8, 14..17])));
    let refused: [&[(usize, usize, &str)]; 4] =
        [&[(0, 0, "x")], &[(5, 9, "")], &[(5, 6, "x"), (9, 9, "x")], &[(8, 14, "")]];
    for edits in refused {
        assert!(document.change(&change(edits), None).is_empty(), "{edits:?}");
    }
    document.change(&change(&[(5, 8, ""), (14, 14, "2 and\n")]), None);
    assert_eq!(document.text().to_string(), "name\n\nname\n2 and\ntwo");
    document.change(&change(&[(5, 5, "1")]), None);
    document.change(&change(&[(21, 21, ".")]), None);
    assert_eq!(document.text().to_string(), "name\n1\nname\n2 and\ntwo.");
    while !document.undo().is_empty() {}
    assert_eq!(document.text().to_string(), "name\none\nname\ntwo");
    document.select(&Selections::default());
    assert!(document.insert("x").is_empty());
}

proptest! {
    #[test]
    fn parts_never_overlap(
        parts in prop::collection::vec(0usize..40, 0..12),
        edits in prop::collection::vec((0usize..40, 0usize..40, "[ab]{0,3}"), 0..5),
    ) {
        let mut ends = parts;
        ends.sort_unstable();
        let parts = Parts::new(ends.as_chunks().0.iter().map(|[start, end]| *start..*end).collect());
        let edits: Vec<_> = edits
            .into_iter()
            .map(|(one, other, text)| Edit::new(one.min(other)..one.max(other), text))
            .collect();
        let Ok(change) = Change::new(edits) else { return Ok(()) };
        let mut moved = parts;
        moved.follow(&change);
        let ranges = moved.ranges();
        prop_assert!(ranges.iter().all(|part| part.start <= part.end));
        prop_assert!(ranges.windows(2).all(|pair| pair[0].end <= pair[1].start));
    }
}
