#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

use proptest::prelude::*;
use text_editor_text::{Query, Text};

/// The start and the end of each match.
fn found(input: &str, is_regex: bool, text: &str) -> Vec<(usize, usize)> {
    let found = Query::new(input, is_regex).unwrap().find(&Text::from(text));
    found.into_iter().map(|range| (range.start, range.end)).collect()
}

fn plain(input: &str, text: &str) -> Vec<(usize, usize)> {
    found(input, false, text)
}

fn regex(input: &str, text: &str) -> Vec<(usize, usize)> {
    found(input, true, text)
}

#[test]
fn signs_of_a_regex_are_plain_text_until_it_is_one() {
    assert_eq!(plain("a.b(", "axb( a.b("), [(5, 9)]);
    assert_eq!(regex(r"a.b\(", "axb( a.b("), [(0, 4), (5, 9)]);
}

#[test]
fn only_an_uppercase_letter_makes_the_case_count() {
    assert_eq!(plain("one", "One one ONE"), [(0, 3), (4, 7), (8, 11)]);
    assert_eq!(plain("One", "One one ONE"), [(0, 3)]);
    assert_eq!(plain("\u{e9}", "\u{c9}\u{e9}"), [(0, 1), (1, 2)]);
    assert_eq!(regex("o[mn]e", "ONE"), [(0, 3)]);
    assert_eq!(regex("[A-Z]ne", "One one"), [(0, 3)]);
}

#[test]
fn a_letter_after_a_backslash_does_not_make_the_case_count() {
    assert_eq!(regex(r"\Sne", "ONE"), [(0, 3)]);
    assert_eq!(regex(r"\\One", r"\one \One"), [(5, 9)]);
    // Without the case, the class of uppercase letters would match every letter.
    assert_eq!(regex(r"\p{Lu}", "oNe"), [(1, 2)]);
    assert_eq!(plain(r"\One", r"\one \One"), [(5, 9)]);
}

#[test]
fn a_position_counts_characters() {
    assert_eq!(plain("b", "\u{e9}b\u{1f980}\u{65e5}b\nb"), [(1, 2), (4, 5), (6, 7)]);
    assert_eq!(plain("\u{1f980}", "\u{e9}\u{1f980}"), [(1, 2)]);
}

#[test]
fn a_regex_knows_the_lines() {
    assert_eq!(regex("^b$", "b\nab\nb"), [(0, 1), (5, 6)]);
    assert_eq!(regex("a.*", "ab\nac"), [(0, 2), (3, 5)]);
    assert_eq!(regex(r"b\nb", "ab\nb!"), [(1, 4)]);
}

#[test]
fn a_match_is_never_empty() {
    assert_eq!(regex("x*", "axxb"), [(1, 3)]);
    assert_eq!(regex("^", "a\nb"), Vec::new());
    assert_eq!(plain("", "ab"), Vec::new());
}

#[test]
fn matches_do_not_overlap() {
    assert_eq!(plain("aa", "aaaaa"), [(0, 2), (2, 4)]);
}

#[test]
fn an_error_of_a_regex_is_one_short_line() {
    for (input, error) in [
        ("(a", "Unclosed group"),
        ("a)", "Unopened group"),
        ("[a", "Unclosed character class"),
        ("*", "Repetition operator missing expression"),
        ("a\\", "Incomplete escape sequence, reached end of pattern prematurely"),
        (r"\w{9999}{9999}", "The input is too large"),
    ] {
        assert_eq!(Query::new(input, true).unwrap_err(), error);
        assert!(Query::new(input, false).is_ok());
    }
}

#[test]
fn an_escaped_text_matches_itself() {
    let text = "a.b*(c)[d]\\e{2} #f-g&~";
    assert_eq!(regex(&Query::escape(text), text), [(0, text.len())]);
}

/// The matches of a plain text, found character by character.
fn naive(input: &str, text: &str) -> Vec<(usize, usize)> {
    let ignores_case = !input.chars().any(char::is_uppercase);
    let folded = |text: &str| -> Vec<char> {
        let fold =
            |character: char| if ignores_case { character.to_ascii_lowercase() } else { character };
        text.chars().map(fold).collect()
    };
    let (input, text) = (folded(input), folded(text));
    let mut found = Vec::new();
    let mut at = 0;
    while !input.is_empty() && at + input.len() <= text.len() {
        if text[at..].starts_with(&input) {
            found.push((at, at + input.len()));
            at += input.len();
        } else {
            at += 1;
        }
    }
    found
}

proptest! {
    #[test]
    fn a_plain_text_is_found_at_each_of_its_places(
        input in "[aAb.\u{65e5}]{0,3}",
        text in "[aAbB.\n\u{65e5}]{0,40}",
    ) {
        prop_assert_eq!(plain(&input, &text), naive(&input, &text));
    }
}
