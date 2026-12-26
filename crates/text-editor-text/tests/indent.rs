#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

use proptest::prelude::*;
use text_editor_text::{
    Blocks, Change, Document, Place, Selection, Selections, Starts, Syntax, Text, indent_unit,
};

const UNIT: &str = "    ";

/// Reads a text with `|` at each cursor, or with `<` and `>` around each selection.
fn read(marked: &str) -> Document {
    let (mut text, mut selections, mut anchor) = (String::new(), Vec::new(), 0);
    for character in marked.chars() {
        let here = text.chars().count();
        match character {
            '|' => selections.push(Selection::cursor(here)),
            '<' => anchor = here,
            '>' => selections.push(Selection { anchor, head: here }),
            _ => text.push(character),
        }
    }
    let mut document = Document::new(Text::from(text.as_str()));
    document.select(&Selections::new(selections));
    document
}

fn marked(document: &Document) -> String {
    let mut text: Vec<char> = document.text().to_string().chars().collect();
    let selections: Vec<_> = document.selections().iter().collect();
    for selection in selections.into_iter().rev() {
        if selection.is_empty() {
            text.insert(selection.head, '|');
        } else {
            text.insert(selection.range().end, '>');
            text.insert(selection.range().start, '<');
        }
    }
    text.into_iter().collect()
}

/// The syntax of a text in which a comment starts with `#`, and strings have double quotes.
fn syntax(text: &Text) -> impl Fn(Place) -> Syntax + use<> {
    let mut lines = vec![Vec::new()];
    let mut now = Syntax::Code;
    for character in text.to_string().chars() {
        let line = lines.last_mut().unwrap();
        match (character, now) {
            ('\n', _) => {
                now = if now == Syntax::Literal { now } else { Syntax::Code };
                line.push(now);
                lines.push(Vec::new());
                continue;
            }
            ('#', Syntax::Code) => now = Syntax::Comment,
            ('"', Syntax::Code) => now = Syntax::Literal,
            ('"', Syntax::Literal) => {
                line.push(now);
                now = Syntax::Code;
                continue;
            }
            _ => {}
        }
        line.push(now);
    }
    move |place| lines[place.line].get(place.column).copied().unwrap_or(Syntax::Code)
}

fn after(text: &str, edit: impl Fn(&mut Document, &dyn Fn(Place) -> Syntax) -> Change) -> String {
    let mut document = read(text);
    let before = document.clone();
    let syntax = syntax(document.text());
    let change = edit(&mut document, &syntax);
    let mut copy = before.text().clone();
    change.apply(&mut copy).unwrap();
    assert_eq!(copy, *document.text(), "the change is the one that was made");
    let result = marked(&document);
    if !change.is_empty() {
        document.undo();
        assert_eq!(marked(&document), marked(&before), "one undo is enough");
    }
    result
}

fn enter(text: &str) -> String {
    after(text, |document, syntax| document.new_line(UNIT, Blocks::None, syntax))
}

fn enter_in_code(text: &str) -> String {
    after(text, |document, syntax| document.new_line(UNIT, Blocks::Brackets, syntax))
}

fn enter_after_colon(text: &str) -> String {
    after(text, |document, syntax| document.new_line(UNIT, Blocks::After(Starts::new(':')), syntax))
}

/// Breaks a line at `^` in a language with list items and indented texts, such as YAML. A character
/// in `closing` is typed after that.
fn enter_in_list(text: &str, closing: Option<char>) -> String {
    let words = ["|", ">-"].map(String::from);
    let blocks = Blocks::After(Starts { block: ':', text: &words, item: Some('-') });
    let mut document = Document::new(Text::from(text.replace('^', "").as_str()));
    let cursor = text.chars().position(|character| character == '^').unwrap();
    document.select(&Selections::new(vec![Selection::cursor(cursor)]));
    let own = syntax(document.text());
    document.new_line("  ", blocks, own);
    if let Some(closing) = closing {
        let own = syntax(document.text());
        document.insert_closing(closing, blocks, own);
    }
    let mut result: Vec<char> = document.text().to_string().chars().collect();
    result.insert(document.selections().primary().head, '^');
    result.into_iter().collect()
}

fn close(text: &str, bracket: char) -> String {
    after(text, |document, syntax| document.insert_closing(bracket, Blocks::Brackets, syntax))
}

fn tab(text: &str) -> String {
    after(text, |document, syntax| document.indent(UNIT, Blocks::Brackets, syntax))
}

fn unit(text: &str) -> Option<String> {
    indent_unit(&Text::from(text))
}

#[test]
fn the_unit_is_the_one_of_most_lines() {
    let spaces = |count| Some(" ".repeat(count));
    assert_eq!(unit("a {\n\tb\n\n\tc\n}\n  d"), Some("\t".into()));
    assert_eq!(unit("a {\n  b {\n    c\n  }\n}"), spaces(2));
    assert_eq!(unit("a {\n    b {\n        c\n    }\n      d\n}"), spaces(4));
    assert_eq!(unit("a\n   b\na\n   b\n     c"), spaces(3));
    assert_eq!(unit("a\n        b"), spaces(8));
    for text in ["", "a\nb\n", "/*\n * a\n */", "a\n     b", "    \na"] {
        assert_eq!(unit(text), None, "{text:?}");
    }
}

#[test]
fn a_new_line_keeps_the_indentation() {
    assert_eq!(enter("    a|"), "    a\n    |");
    assert_eq!(enter("\ta|b"), "\ta\n\t|b");
    assert_eq!(enter("a|"), "a\n|");
    assert_eq!(enter("    a  <b c>  d"), "    a\n    |d");
}

#[test]
fn a_new_line_after_the_start_of_an_indented_block_is_deeper() {
    assert_eq!(enter_after_colon("  if a:|"), "  if a:\n      |");
    assert_eq!(enter_after_colon("if a:  # why|"), "if a:  # why\n    |");
    assert_eq!(enter_after_colon("a = f(|)"), "a = f(\n    |\n)");
    assert_eq!(enter_after_colon("a: b|"), "a: b\n|");
    assert_eq!(enter_after_colon("a \":\"|"), "a \":\"\n|");
    assert_eq!(enter_after_colon("a # b:|"), "a # b:\n|");
    assert_eq!(enter_in_code("  a:|"), "  a:\n  |");
}

#[test]
fn the_lines_of_a_list_item_are_below_its_first_name() {
    for (text, expected) in [
        ("- name: x^", "- name: x\n  ^"),
        ("  -   name: x  # y^", "  -   name: x  # y\n      ^"),
        ("- - name: x^", "- - name: x\n    ^"),
        ("- name:^", "- name:\n    ^"),
        ("- a: {^}", "- a: {\n    ^\n  }"),
        ("- [^", "- [\n    ^"),
        // These are no names, so the next line is another item.
        ("- x^", "- x\n^"),
        ("- http://x^", "- http://x\n^"),
        ("- \"a: b\"^", "- \"a: b\"\n^"),
        ("- x  # a: b^", "- x  # a: b\n^"),
        ("-x: y^", "-x: y\n^"),
        ("- na^me: x", "- na\n^me: x"),
        ("^- name: x", "\n^- name: x"),
        ("- \n^", "- \n\n^"),
    ] {
        assert_eq!(enter_in_list(text, None), expected, "{text}");
    }
    assert_eq!(enter_in_list("- a: [b,^", Some(']')), "- a: [b,\n  ]^");
    assert_eq!(enter_in_list("- a: [\n    b,^]", None), "- a: [\n    b,\n  ^]");
}

#[test]
fn an_indented_text_starts_after_a_word_of_its_own() {
    for (text, expected) in [
        ("a: |^", "a: |\n  ^"),
        ("  a: >-  # b^", "  a: >-  # b\n    ^"),
        ("- a: |^", "- a: |\n    ^"),
        ("- |^", "- |\n  ^"),
        ("a: b|^", "a: b|\n^"),
        ("a: >^", "a: >\n^"),
        ("a: \"|\"^", "a: \"|\"\n^"),
    ] {
        assert_eq!(enter_in_list(text, None), expected, "{text}");
    }
}

#[test]
fn an_indented_block_ends_where_the_user_ends_it() {
    assert_eq!(enter_after_colon("if a:\n    b\n    |"), "if a:\n    b\n\n    |");
    assert_eq!(enter_after_colon("if a:\n    b\n|"), "if a:\n    b\n\n|");
}

#[test]
fn a_new_line_after_an_opening_bracket_is_deeper() {
    assert_eq!(enter("  a {|"), "  a {\n      |");
    assert_eq!(enter("a(  |b"), "a(\n    |b");
    assert_eq!(enter("a[ # why|"), "a[ # why\n    |");
    assert_eq!(enter("a \"{\"|"), "a \"{\"\n|");
    assert_eq!(enter("a # {|"), "a # {\n|");
}

#[test]
fn a_new_line_between_two_brackets_opens_them() {
    assert_eq!(enter("  a {|}"), "  a {\n      |\n  }");
    assert_eq!(enter("a( | );"), "a(\n    |\n);");
    assert_eq!(enter("a(b, [|])"), "a(b, [\n    |\n])");
    assert_eq!(enter("a (|}"), "a (\n    |}");
}

#[test]
fn a_new_line_before_a_closing_bracket_moves_it_to_its_opening_one() {
    assert_eq!(enter("a(\n    b,|)"), "a(\n    b,\n|)");
    assert_eq!(enter("  a(b|)"), "  a(b\n  |)");
    assert_eq!(enter("    a|)"), "    a\n    |)");
}

#[test]
fn a_new_line_leaves_no_spaces_at_the_end_of_a_line() {
    assert_eq!(enter("    a  |"), "    a\n    |");
    assert_eq!(enter("    |"), "\n    |");
    assert_eq!(enter("  |  a"), "\n    |a");
    assert_eq!(enter("|    a"), "\n    |a");
    assert_eq!(enter("a|  "), "a\n|");
}

#[test]
fn a_new_line_after_an_empty_one_is_indented_in_code_only() {
    let text = "a {\n    b {\n    }\n|\n    c\n}";
    assert_eq!(enter_in_code(text), "a {\n    b {\n    }\n\n    |\n    c\n}");
    assert_eq!(enter(text), "a {\n    b {\n    }\n\n|\n    c\n}");
    assert_eq!(enter_in_code("a {\n|\n}"), "a {\n\n    |\n}");
    assert_eq!(enter_in_code("a {\n    b\n}\n|"), "a {\n    b\n}\n\n|");
    assert_eq!(enter_in_code("|"), "\n|");
    assert_eq!(enter_in_code("    |"), "\n    |");
    // A line with letters after the cursor keeps its own indentation.
    assert_eq!(enter_in_code("    a\n|b"), "    a\n\n|b");
}

#[test]
fn a_new_line_happens_at_each_cursor() {
    assert_eq!(enter("a {|}\n  b|\n|"), "a {\n    |\n}\n  b\n  |\n\n|");
    assert_eq!(enter("a  |  |  b|c"), "a\n|b\n|c");
}

#[test]
fn a_closing_bracket_moves_its_line_to_the_opening_one() {
    assert_eq!(close("  a {\n      b\n      |", '}'), "  a {\n      b\n  }|");
    assert_eq!(close("a(\n    b(c),\n    |;", ')'), "a(\n    b(c),\n)|;");
    assert_eq!(close("    a(b, [\n|", ']'), "    a(b, [\n    ]|");
    assert_eq!(close("a {\n    <b>", '}'), "a {\n}|");
}

#[test]
fn a_closing_bracket_without_a_match_moves_nothing() {
    assert_eq!(close("a()\n    |", ')'), "a()\n    )|");
    assert_eq!(close("a {\n    b|", '}'), "a {\n    b}|");
    assert_eq!(close("|", '}'), "}|");
}

#[test]
fn brackets_in_comments_and_strings_do_not_count() {
    assert_eq!(close("  a {\n # {\n \"{ }\"\n      |", '}'), "  a {\n # {\n \"{ }\"\n  }|");
    assert_eq!(close("{\n  a \"{\n    |", '}'), "{\n  a \"{\n    }|");
    assert_eq!(close("  {\n  a \"{\n|", '}'), "  {\n  a \"{\n}|");
}

#[test]
fn a_closing_bracket_at_each_cursor_moves_each_line() {
    assert_eq!(close("a {\n    |\nb {\n    |", '}'), "a {\n}|\nb {\n}|");
    assert_eq!(close("a {\n  |  |", '}'), "a {\n}|  }|");
}

#[test]
fn a_tab_indents_the_line_like_the_one_above() {
    assert_eq!(tab("    a\n\nb|c"), "    a\n\n    b|c");
    assert_eq!(tab("  a {\n|"), "  a {\n      |");
    assert_eq!(tab("a( # why\n|b"), "a( # why\n    |b");
    assert_eq!(tab("a\n        b|"), "a\nb|");
    assert_eq!(tab("\ta\n    |b"), "\ta\n\t|b");
    assert_eq!(tab("  |a"), "|a");
}

#[test]
fn a_tab_in_a_right_line_only_leaves_the_indentation() {
    assert_eq!(tab("  a\n  b|c"), "  a\n  b|c");
    assert_eq!(tab("  a\n|  b"), "  a\n  |b");
    assert_eq!(tab("  a\n |  b"), "  a\n  |b");
}

#[test]
fn a_tab_moves_a_closing_bracket_to_its_opening_one() {
    assert_eq!(tab("a\n    .b(\n        c\n        |)"), "a\n    .b(\n        c\n    |)");
    assert_eq!(tab("a {\n    b\n        .c()\n    |}"), "a {\n    b\n        .c()\n|}");
    assert_eq!(tab("    a\n    |)"), "    a\n|)");
    assert_eq!(tab("  a\n  |)"), "  a\n|)");
}

#[test]
fn a_tab_indents_the_selected_lines_from_top_to_bottom() {
    let text = "<a {\nb(\nc,\n\n  \n)\n}\nd>";
    let expected = "<a {\n    b(\n        c,\n\n  \n    )\n}\nd>";
    assert_eq!(tab(text), expected);
    assert_eq!(tab(expected), expected);
    assert_eq!(tab("a {\n<b\n>c"), "a {\n<    b\n>c");
}

#[test]
fn a_tab_in_a_string_of_several_lines_inserts_one_unit() {
    assert_eq!(tab("  a \"\n b|\nc\""), "  a \"\n b    |\nc\"");
    assert_eq!(tab("a {\n<\"\n b\n \";\nc>"), "a {\n<    \"\n b\n \";\n    c>");
}

#[test]
fn one_unit_is_added_or_removed_without_a_look_at_the_brackets() {
    let add = |text: &str| after(text, |document, _| document.add_indent(UNIT));
    assert_eq!(add("a|b"), "a    |b");
    assert_eq!(add("<a\n\n  b>\nc"), "<    a\n\n      b>\nc");
    let remove = |text: &str, unit| after(text, |document, _| document.remove_indent(unit));
    assert_eq!(remove("      a|", UNIT), "  a|");
    assert_eq!(remove("  |  a", UNIT), "|a");
    assert_eq!(remove("  a|", UNIT), "a|");
    assert_eq!(remove("\t\ta|", UNIT), "\ta|");
    assert_eq!(remove("\t  a|", "\t"), "  a|");
    assert_eq!(remove("      a|", "\t"), "  a|");
    assert_eq!(remove("a|", UNIT), "a|");
    assert_eq!(remove("<    a\n        b\nc>", UNIT), "<a\n    b\nc>");
}

proptest! {
    #[test]
    fn no_text_is_lost_when_lines_are_indented(
        text in "([ \t]{0,3}[a{}()\"#]{0,3}\n?){0,8}",
        places in prop::collection::vec((0..40_usize, 0..40_usize), 1..4),
        which in 0..5,
        blocks in prop::sample::select(vec![
            Blocks::None,
            Blocks::Brackets,
            Blocks::After(Starts::new('a')),
            Blocks::After(Starts { block: 'a', text: &[], item: Some('{') }),
        ]),
    ) {
        let mut document = Document::new(Text::from(text.as_str()));
        let list = places.into_iter().map(|(anchor, head)| Selection { anchor, head }).collect();
        document.select(&Selections::new(list));
        let before = document.clone();
        let syntax = syntax(document.text());
        let change = match which {
            0 => document.indent(UNIT, Blocks::Brackets, &syntax),
            1 => document.add_indent(UNIT),
            2 => document.remove_indent(UNIT),
            3 => document.new_line(UNIT, blocks, &syntax),
            _ => document.insert_closing('}', Blocks::Brackets, &syntax),
        };
        let mut copy = before.text().clone();
        change.apply(&mut copy).unwrap();
        prop_assert_eq!(&copy, document.text());
        let end = document.text().len();
        prop_assert!(document.selections().iter().all(|selection| selection.range().end <= end));
        if which < 3 {
            let letters = |text: &Text| text.to_string().replace([' ', '\t'], "");
            let had_selection = before.selections().iter().any(|selection| !selection.is_empty());
            if which != 1 || had_selection {
                prop_assert_eq!(letters(document.text()), letters(before.text()));
            }
        }
        if !change.is_empty() {
            document.undo();
        }
        prop_assert_eq!(document.text(), before.text());
    }
}
