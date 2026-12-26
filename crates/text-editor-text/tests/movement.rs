#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

use proptest::prelude::*;
use text_editor_text::{Area, Extent, Find, Movement, Object, Reach, Text, Use};

/// Returns the text without its `|`, and the position of this mark.
fn marked(text: &str) -> (Text, usize) {
    let (before, after) = text.split_once('|').unwrap();
    (Text::from(format!("{before}{after}").as_str()), before.chars().count())
}

fn mark(text: &Text, at: usize) -> String {
    let (before, after) = (text.slice(0..at), text.slice(at..text.len()));
    format!("{before}|{after}")
}

fn go(text: &str, movement: Movement, count: Option<usize>, used: Use) -> Option<(String, Extent)> {
    let (text, at) = marked(text);
    let Reach { head, extent } = movement.go(&text, at, count, used)?;
    Some((mark(&text, head), extent))
}

/// The movement of a cursor, which stays on a character of a line.
fn moved(text: &str, name: &str, count: usize) -> Option<String> {
    let count = Some(count).filter(|count| *count > 0);
    go(text, name.parse().unwrap(), count, Use::Cursor).map(|(text, _)| text)
}

#[test]
fn a_movement_ends_at_its_target() {
    for (before, name, count, after) in [
        ("a|bc", "left", 0, "|abc"),
        ("abc|d", "left", 9, "|abcd"),
        ("a|bc\nd", "right", 9, "ab|c\nd"),
        ("  a|b", "line-start", 0, "|  ab"),
        ("  ab|", "line-text", 0, "  |ab"),
        // The accent belongs to the second space.
        ("  \u{301}ab|", "line-text", 0, " | \u{301}ab"),
        ("|ab  \ncd", "line-end", 0, "ab | \ncd"),
        ("|ab\ncd", "line-end", 2, "ab\nc|d"),
        ("|ab  ", "line-text-end", 0, "a|b  "),
        ("|abcd", "column", 3, "ab|cd"),
        ("|abcd", "column", 9, "abc|d"),
        ("a|b\n  c\n d", "line-below", 0, "ab\n  |c\n d"),
        ("a|b\n  c\n d", "line-below", 9, "ab\n  c\n |d"),
        ("a\n  b\nc|", "line-above", 0, "a\n  |b\nc"),
        ("  a|b\nc", "line-here", 0, "  |ab\nc"),
        ("|a.b c", "word", 0, "a|.b c"),
        ("|a.b c", "word", 2, "a.|b c"),
        ("|a.b c", "long-word", 0, "a.b |c"),
        ("|a\n\nb", "word", 0, "a\n|\nb"),
        ("|a\n  b", "word", 0, "a\n  |b"),
        ("|a.b c", "word-end", 0, "a|.b c"),
        ("|a.b c", "long-word-end", 0, "a.|b c"),
        ("a|b\n cd", "word-end", 0, "ab\n c|d"),
        ("a bc|d", "word-before", 0, "a |bcd"),
        ("a.b |c", "long-word-before", 0, "|a.b c"),
        ("ab c|d", "word-end-before", 0, "a|b cd"),
        ("a.b |c", "long-word-end-before", 0, "a.|b c"),
        ("|a\nb\n\nc\n\nd", "paragraph", 0, "a\nb\n|\nc\n\nd"),
        ("|a\nb\n\nc\n\nd", "paragraph", 2, "a\nb\n\nc\n|\nd"),
        ("a\n\nb\n|c", "paragraph-before", 0, "a\n|\nb\nc"),
        ("|f(a[1])", "pair", 0, "f(a[1]|)"),
        ("f(a[1]|)", "pair", 0, "f|(a[1])"),
        ("|a\nb\nc\nd", "pair", 50, "a\n|b\nc\nd"),
        ("f(a, (b|))", "opening-(", 2, "f|(a, (b))"),
        ("{ a|; }", "closing-}", 0, "{ a; |}"),
        ("a\nb\nc|", "text-start", 0, "|a\nb\nc"),
        ("a\nb\nc|", "text-start", 2, "a\n|b\nc"),
        ("|a\nb\nc\n", "text-end", 0, "a\nb\n|c\n"),
        ("|a\nb\nc", "text-end", 2, "a\n|b\nc"),
        // One letter that has several characters.
        ("|e\u{301}b", "right", 0, "e\u{301}|b"),
    ] {
        assert_eq!(moved(before, name, count).as_deref(), Some(after), "{before:?} {name} {count}");
    }
}

#[test]
fn a_movement_without_a_target_fails() {
    for (text, name) in [
        ("|a", "left"),
        ("a|", "right"),
        ("a\n|b", "line-below"),
        ("|a\nb", "line-above"),
        ("|a", "word-before"),
        ("ab|c", "word-end"),
        ("a|b", "pair"),
        ("(a|", "pair"),
        ("a|)", "opening-("),
    ] {
        assert_eq!(moved(text, name, 0), None, "{text:?} {name}");
    }
}

/// The rest of a word is the target of a change. A word at the end of a line has no space behind it.
#[test]
fn a_target_has_an_extent() {
    for (before, name, after, extent) in [
        ("|ab cd", "word", "ab |cd", Extent::Before),
        ("|ab cd", "word-rest", "a|b cd", Extent::Through),
        ("ab| cd", "word-rest", "ab |cd", Extent::Before),
        ("|ab cd", "word-end", "a|b cd", Extent::Through),
        ("|ab", "right", "a|b", Extent::Before),
        ("|a\nb", "line-below", "a\n|b", Extent::Lines),
    ] {
        let target = go(before, name.parse().unwrap(), None, Use::Target);
        assert_eq!(target, Some((after.to_owned(), extent)), "{before:?} {name}");
    }
}

#[test]
fn a_search_in_the_line_can_stop_before_the_character() {
    let find = |is_forward, is_before, is_again| {
        Movement::Find(Find { character: 'x', is_forward, is_before, is_again })
    };
    for (before, movement, count, after) in [
        ("|a x x", find(true, false, false), 1, Some("a |x x")),
        ("|a x x", find(true, false, false), 2, Some("a x |x")),
        ("|a x x", find(true, false, false), 3, None),
        ("|a x x", find(true, true, false), 1, Some("a| x x")),
        ("a| x x", find(true, true, false), 1, Some("a| x x")),
        ("a| x x", find(true, true, true), 1, Some("a x| x")),
        ("x x a|", find(false, false, false), 1, Some("x |x a")),
        ("x x a|", find(false, true, false), 1, Some("x x| a")),
        ("|a\nx", find(true, false, false), 1, None),
    ] {
        let found = go(before, movement, Some(count), Use::Cursor).map(|(text, _)| text);
        assert_eq!(found.as_deref(), after, "{before:?} {movement:?} {count}");
    }
}

#[test]
fn each_name_belongs_to_one_movement_or_object() {
    for name in ["left", "long-word-end-before", "opening-{", "closing-)", "text-end"] {
        assert_eq!(name.parse::<Movement>().unwrap().to_string(), name);
    }
    for name in ["word", "long-word", "paragraph", "\"", "(", "<", "tag"] {
        assert_eq!(name.parse::<Object>().unwrap().to_string(), name);
    }
    assert_eq!("leftt".parse::<Movement>(), Err(()));
    assert_eq!(")".parse::<Object>(), Err(()));
}

proptest! {
    #[test]
    fn each_movement_ends_at_the_start_of_a_letter(
        text in "[ab_.() \t\u{301}\u{65e5}\n\"'<>/]{0,40}",
        place in 0..40_usize,
        count in proptest::option::of(0..5_usize),
        used in 0..3_usize,
        name in 0..29_usize,
    ) {
        const NAMES: [&str; 29] = [
            "left", "right", "line-start", "line-text", "line-end", "line-text-end", "column",
            "line-above", "line-below", "line-here", "word", "long-word", "word-end",
            "long-word-end", "word-before", "long-word-before", "word-end-before",
            "long-word-end-before", "word-rest", "long-word-rest", "paragraph",
            "paragraph-before", "pair", "opening-(", "closing-)", "opening-{", "closing-}",
            "text-start", "text-end",
        ];
        let text = Text::from(text.as_str());
        let from = text.character_start(place.min(text.len()));
        let used = [Use::Cursor, Use::Selection, Use::Target][used];
        let movement: Movement = NAMES[name].parse().unwrap();
        if let Some(reach) = movement.go(&text, from, count, used) {
            prop_assert!(reach.head <= text.len());
            prop_assert_eq!(text.character_start(reach.head), reach.head);
            let range = Area::between(&text, from, reach).range(&text);
            prop_assert!(range.start <= range.end && range.end <= text.len());
        }
    }

    /// An object is found at each position, or not, but never outside of the text.
    #[test]
    fn each_object_is_in_the_text(
        text in "[ab_.()\\[\\] \t\n\"'<>/]{0,40}",
        place in 0..40_usize,
        times in 1..4_usize,
        is_around: bool,
        name in 0..11_usize,
    ) {
        const NAMES: [&str; 11] =
            ["word", "long-word", "paragraph", "\"", "'", "`", "(", "[", "{", "<", "tag"];
        let text = Text::from(text.as_str());
        let at = place.min(text.len());
        let object: Object = NAMES[name].parse().unwrap();
        if let Some(area) = object.at(&text, at, times, is_around) {
            let range = area.range(&text);
            prop_assert!(range.start <= range.end && range.end <= text.len());
            if let Some(more) = object.beyond(&text, &range, false, (1, is_around)) {
                prop_assert!(more.range(&text).end <= text.len());
            }
        }
    }
}
