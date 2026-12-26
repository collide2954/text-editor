use proptest::prelude::*;
use text_editor_text::{Blocks, Document, Selection, Selections, Signs, Syntax, Text};

fn document(text: &str, selections: &[(usize, usize)]) -> Document {
    let mut document = Document::new(Text::from(text));
    let list = selections.iter().map(|&(anchor, head)| Selection { anchor, head }).collect();
    document.select(&Selections::new(list));
    document
}

fn toggle(document: &mut Document, sign: &str) {
    document.toggle_comment(Signs::line(sign), Blocks::Brackets, |_| Syntax::Code);
}

/// The text after a change to comments or back, with the first selection.
fn toggled(text: &str, selection: (usize, usize)) -> (String, (usize, usize)) {
    let mut document = document(text, &[selection]);
    toggle(&mut document, "//");
    let Selection { anchor, head } = document.selections().primary();
    (document.text().to_string(), (anchor, head))
}

fn case(text: &str, selection: (usize, usize)) -> (String, (usize, usize)) {
    (text.to_owned(), selection)
}

#[test]
fn the_line_of_the_cursor_becomes_a_comment_and_comes_back() {
    assert_eq!(toggled("a\n\tb()\nc", (4, 4)), case("a\n\t// b()\nc", (7, 7)));
    assert_eq!(toggled("a\n\t// b()\nc", (7, 7)), case("a\n\tb()\nc", (4, 4)));
    assert_eq!(toggled("a\n\t//b()\nc", (2, 2)), case("a\n\tb()\nc", (2, 2)));
}

#[test]
fn selected_lines_keep_their_shape_and_stay_selected() {
    let (code, comment) = ("if a {\n\tb()\n\n}\nc", "// if a {\n// \tb()\n\n// }\nc");
    assert_eq!(toggled(code, (0, 15)), case(comment, (0, 24)));
    assert_eq!(toggled(comment, (24, 0)), case(code, (15, 0)));
    let inner = "\tif a {\n\t\tb()\n\t}";
    assert_eq!(toggled(inner, (3, 13)).0, "\t// if a {\n\t// \tb()\n\t}");
}

#[test]
fn a_selection_that_ends_before_a_line_leaves_that_line() {
    assert_eq!(toggled("a\nb\n", (0, 2)), case("// a\nb\n", (0, 5)));
}

#[test]
fn one_line_that_is_no_comment_makes_all_of_them_comments() {
    assert_eq!(toggled("// a\nb", (0, 6)).0, "// // a\n// b");
}

#[test]
fn documentation_is_not_taken_apart() {
    for text in ["/// a", "//! a", "////"] {
        let comment = format!("// {text}");
        assert_eq!(toggled(text, (0, 0)).0, comment);
        assert_eq!(toggled(&comment, (0, 0)).0, text);
    }
}

#[test]
fn a_compiler_directive_is_no_comment() {
    for text in ["//go:build linux", "\t//nolint:errcheck", "//a1:9"] {
        let comment = text.replacen("//", "// //", 1);
        assert_eq!(toggled(text, (0, 0)).0, comment);
        assert_eq!(toggled(&comment, (0, 0)).0, text);
    }
    assert_eq!(
        toggled("//go:embed a\nvar a string", (0, 14)).0,
        "// //go:embed a\n// var a string"
    );
    for comment in ["//http://a", "//a: b", "//:a", "//A:b", "//a b:c", "//a_b:c", "//a:"] {
        assert_eq!(toggled(comment, (0, 0)).0, comment[2..], "{comment}");
    }
    assert_eq!(toggled("// go:build linux", (0, 0)).0, "go:build linux");
}

#[test]
fn an_empty_line_alone_gets_the_sign_before_the_cursor() {
    assert_eq!(toggled("a\n\t\nb", (3, 3)), case("a\n\t// \nb", (6, 6)));
    assert_eq!(toggled("", (0, 0)), case("// ", (3, 3)));
}

#[test]
fn each_line_with_a_cursor_changes_once_and_with_one_undo() {
    let mut document = document("ab\nc\nd", &[(0, 0), (1, 1), (5, 5)]);
    document.insert("x");
    let before = document.clone();
    toggle(&mut document, "#");
    assert_eq!(document.text().to_string(), "# xaxb\nc\n# xd");
    document.insert("y");
    document.undo();
    document.undo();
    assert_eq!(document.text().to_string(), before.text().to_string());
    assert_eq!(document.selections(), before.selections());
}

proptest! {
    #[test]
    fn a_change_to_comments_can_always_be_taken_back(
        text in "([ \t]{0,2}(/{0,3}|!)(a|a:b)?[ ]?\n?){0,8}",
        anchor in 0..40_usize,
        head in 0..40_usize,
    ) {
        let mut document = document(&text, &[(anchor, head)]);
        toggle(&mut document, "//");
        let once = document.text().to_string();
        prop_assert_ne!(&once, &text);
        if once.len() > text.len() {
            toggle(&mut document, "//");
            prop_assert_eq!(document.text().to_string(), text);
        }
    }
}
