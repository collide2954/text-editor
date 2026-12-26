//! Tests of the layout of the list.

use proptest::prelude::*;
use text_editor_interface::text::length;
use text_editor_interface::{Binding, Line, Tone};
use wasm_plugin_which_key::{Style, pages};

fn binding(keys: &str, command: &str) -> Binding {
    Binding { keys: keys.into(), command: command.into(), help: format!("Runs {command}.") }
}

fn bindings(list: &[(&str, &str)]) -> Vec<Binding> {
    list.iter().map(|(keys, command)| binding(keys, command)).collect()
}

/// Returns a line as text.
fn text(line: &Line) -> String {
    let mut text = String::new();
    for piece in &line.pieces {
        let cell = usize::from(piece.cell);
        assert!(length(&text) <= cell, "{line:?} has parts that overlap");
        text.extend(std::iter::repeat_n(' ', cell - length(&text)));
        text.push_str(&piece.text);
    }
    text
}

fn texts(pages: &[Vec<Line>]) -> Vec<Vec<String>> {
    pages.iter().map(|page| page.iter().map(text).collect()).collect()
}

/// Returns the keys of the list from the first to the last.
fn order(next: &[Binding]) -> Vec<String> {
    let pages = texts(&pages(next, Style::Descriptions, 80, 1));
    let first = |page: Vec<String>| page[0].split(' ').next().unwrap_or_default().to_owned();
    pages.into_iter().map(first).collect()
}

#[test]
fn the_keys_have_the_order_of_which_key() {
    let keys =
        ["C-s", "left", "T", "M-x", "C-S-v", "b", "C-RET", "t", "SPC", "*", "C-T", "C-t", "1"];
    let next: Vec<_> = keys.iter().map(|keys| binding(keys, "a")).collect();
    let expected =
        ["SPC", "*", "1", "b", "t", "T", "C-RET", "C-s", "C-S-v", "C-t", "C-T", "M-x", "left"];
    assert_eq!(order(&next), expected);
}

#[test]
fn keys_with_the_same_start_are_a_group() {
    let next = bindings(&[("C-x", "one"), ("p f", "two"), ("p s", "three"), ("v a b", "four")]);
    let lines = ["p    2 keys", "v    1 key", "C-x  one"];
    assert_eq!(texts(&pages(&next, Style::Names, 11, 6)), [lines]);
}

#[test]
fn a_list_fills_its_lines_from_top_to_bottom() {
    let next =
        bindings(&[("a", "one"), ("b", "two"), ("c", "three"), ("d", "four"), ("e", "five")]);
    let list = |width, lines| texts(&pages(&next, Style::Names, width, lines));
    assert_eq!(list(80, 6), [["a  one    b  two    c  three    d  four    e  five"]]);
    assert_eq!(list(30, 6), [["a  one    c  three    e  five", "b  two    d  four"]]);
    let narrow = [["a  one", "b  two"], ["c  three", "d  four"], ["e  five", ""]];
    assert_eq!(list(10, 2), narrow, "the pages have the same height");
    assert_eq!(list(7, 6), [["a  one", "b  two", "c  thr\u{2026}", "d  four", "e  five"]]);
}

#[test]
fn a_description_follows_its_command() {
    let next = bindings(&[("a", "one"), ("C-b", "three"), ("p s", "four"), ("p t", "five")]);
    let lines = ["a    one     Runs one.", "p    2 keys", "C-b  three   Runs three."];
    assert_eq!(texts(&pages(&next, Style::Descriptions, 80, 3)), [lines]);
    let cut = texts(&pages(&next, Style::Descriptions, 16, 3));
    assert_eq!(cut[0][0], "a    one     Ru\u{2026}");
}

fn any_binding() -> impl Strategy<Value = Binding> {
    ("(C-|M-)?[a-dA-D]( [a-c]){0,2}", "[a-z]{1,30}").prop_map(|(keys, name)| binding(&keys, &name))
}

proptest! {
    #[test]
    fn each_key_is_on_one_page(
        next in prop::collection::vec(any_binding(), 0..60),
        width in 0..200_usize,
        lines in 0..9_usize,
        has_help: bool,
    ) {
        let style = if has_help { Style::Descriptions } else { Style::Names };
        let pages = pages(&next, style, width, lines);
        let mut found = 0;
        for page in &pages {
            prop_assert!(!page.is_empty() && page.len() <= lines.max(1));
            prop_assert_eq!(page.len(), pages[0].len());
            for line in page {
                prop_assert!(length(&text(line)) <= width);
                found += line.pieces.iter().filter(|piece| piece.tone == Tone::Plain).count();
            }
        }
        let mut keys: Vec<_> = next.iter().filter_map(|next| next.keys.split(' ').next()).collect();
        keys.sort_unstable();
        keys.dedup();
        prop_assert!(width == 0 || found == keys.len());
    }
}
