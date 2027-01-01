//! The keys of the table in the real window, without its process.
#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]
#![allow(dead_code, reason = "each test program uses a part of the session")]

mod session;

use session::{Session, TEXTS, table};
use text_editor_protocol::Call;

/// Runs keys that real Vim 9.1 ran too. `sample.json` has its text, cursor and unnamed register.
///
/// The sample is from the generated sequences of `compare.rs`. It leaves out the sequences with
/// another result, because Vim differs there by design or by accident:
///
/// - The editor indents and cleans a new line by its own rules.
/// - A copy of an empty text does not change the clipboard.
/// - A text object with a count that is too large does nothing, but Vim still moves the cursor.
/// - `.` puts the text again after a put over a selection, but Vim only deletes.
/// - Vim counts an operator without any change as an undo step.
/// - Lines that replace a block go below all of it, and not below its first line.
///
/// The searches of the sample are plain texts. The script for Vim ignores the case as the editor
/// does, except for `*` and `#`.
#[test]
fn the_sample_has_the_same_result_as_in_vim() {
    let table = table();
    let cases: Vec<(Start, End)> = serde_json::from_str(include_str!("sample.json")).unwrap();
    assert!(cases.len() >= 600);
    for ((text, line, column, commands), end) in cases {
        let mut session = Session::new(TEXTS[text], &table);
        session.prepare(line, column);
        for keys in &commands {
            session.press(keys);
            session.press("<ESC>");
        }
        let (line_after, column_after) = session.place();
        let mut after = session.text();
        if !after.ends_with('\n') {
            after.push('\n');
        }
        let own: End = (after, line_after, column_after, session.clipboard);
        assert_eq!(own, end, "{commands:?} at {line}:{column} of {:?}", TEXTS[text]);
    }
}

/// Runs keys on a text, and returns it with a `|` before the cursor.
fn run(text: &str, keys: &str) -> String {
    let mut session = Session::new(text, &table());
    session.press(keys);
    let (text, at) = (session.text(), session.editor.document().selections().cursor());
    let at = text.char_indices().nth(at).map_or(text.len(), |(at, _)| at);
    format!("{}|{}", &text[..at], &text[at..])
}

/// The sample does not have these keys.
#[test]
fn the_other_keys_work() {
    for (text, keys, expected) in [
        ("one\ntwo\nsix", "lG<C-o>", "o|ne\ntwo\nsix"),
        ("one\ntwo\nsix", "lG<C-o><C-i>", "one\ntwo\n|six"),
        ("one\ntwo\nsix", "lG<C-o><TAB>", "one\ntwo\n|six"),
        ("one\ntwo\nsix", ":2<RET>", "one\n|two\nsix"),
        ("one\ntwo\nsix", "G:0<RET>", "|one\ntwo\nsix"),
        ("one\ntwo\nsix", ":99<RET>", "one\ntwo\n|six"),
        // The search takes the text as it is.
        ("a.b axb a.b", "/a.b<RET>", "a.b axb |a.b"),
        ("a.b axb a.b", "/<M-r>a.b<RET>", "a.b |axb a.b"),
        ("one two", "Wi<C-w>1 <ESC>", "1| two"),
        ("one two", "\"ayeA <C-r>a!<ESC>", "one two one|!"),
        ("one two", "yeA <C-r>\"<C-r>+<ESC>", "one two oneon|e"),
        ("1\n2\n3\n4\n", "qaA.<ESC>jq2@a@@", "1.\n2.\n3.\n4|."),
        // The letter without a single capital stays, so that the keys can be used twice.
        ("maßς", "g~$", "|MAßΣ"),
        ("maß", "gU$", "|MASS"),
    ] {
        assert_eq!(run(text, keys).trim_end(), expected, "{keys}");
    }
}

#[test]
fn a_word_ends_at_another_script() {
    for (text, keys, expected) in [
        ("end漢字かなテスト x", "w", "end|漢字かなテスト x"),
        ("end漢字かなテスト x", "3w", "end漢字かな|テスト x"),
        ("end漢字かなテスト x", "daw", "|漢字かなテスト x"),
        ("end漢字かなテスト x", "4wb", "end漢字かな|テスト x"),
        ("end漢字かなテスト x", "dW", "|x"),
        ("end漢字 weekend end漢字", "*", "end漢字 weekend |end漢字"),
        ("漢字 end漢字", "*", "漢字 end|漢字"),
    ] {
        assert_eq!(run(text, keys), expected, "{text:?} {keys}");
    }
}

#[test]
fn a_block_goes_below_the_last_line_or_takes_the_place_of_lines() {
    for (text, keys, expected) in [
        ("aa\nbb\ncc\n", "<C-v>jjyGp", "aa\nbb\nc|ac\n b\n c\n"),
        ("aa\nbb\ncc\n", "<C-v>jjyGP", "aa\nbb\n|acc\nb\nc\n"),
        ("aa\nbb\ncc", "<C-v>jjyGp", "aa\nbb\nc|ac\n b\n c"),
        ("aa\nbb\ncc\n", "<C-v>jjyGpu", "aa\nbb\n|cc\n"),
        ("aa\nbb\ncc\n", "<C-v>jjyjVp", "aa\n|a\nb\nc\ncc\n"),
        ("aa\nbb\ncc\n", "<C-v>jjyjV2p", "aa\n|a\nb\nc\na\nb\nc\ncc\n"),
        ("aa\nbb\ncc", "<C-v>jyGVp", "aa\nbb\n|a\nb"),
        ("aa\nbb\ncc\n", "<C-v>jjyjVpu", "aa\n|bb\ncc\n"),
        ("aa\nbb\ncc\n", "<C-v>jjyjVpGp", "aa\na\nb\nc\ncc\n|bb\n"),
    ] {
        assert_eq!(run(text, keys), expected, "{text:?} {keys}");
    }
}

/// The first emoji has three characters, and the second one has two.
#[test]
fn an_emoji_of_several_characters_counts_once() {
    let text = "\u{1f469}\u{200d}\u{1f4bb}ab\nplain\n\u{1f44d}\u{1f3fd}cd\n";
    for (keys, expected) in [
        ("rz", "|zab\nplain\n\u{1f44d}\u{1f3fd}cd\n"),
        ("3rz", "zz|z\nplain\n\u{1f44d}\u{1f3fd}cd\n"),
        ("<C-v>jjd", "|ab\nlain\ncd\n"),
        ("<C-v>jjld", "|b\nain\nd\n"),
        // The keys go down and up in the same column.
        ("lj", "\u{1f469}\u{200d}\u{1f4bb}ab\np|lain\n\u{1f44d}\u{1f3fd}cd\n"),
        ("ljjx", "\u{1f469}\u{200d}\u{1f4bb}ab\nplain\n\u{1f44d}\u{1f3fd}|d\n"),
        ("<C-v>jjI-<ESC>", "|-\u{1f469}\u{200d}\u{1f4bb}ab\n-plain\n-\u{1f44d}\u{1f3fd}cd\n"),
        ("<C-v>jjA-<ESC>", "|\u{1f469}\u{200d}\u{1f4bb}-ab\np-lain\n\u{1f44d}\u{1f3fd}-cd\n"),
        ("l<C-v>jcw<ESC>", "\u{1f469}\u{200d}\u{1f4bb}|wb\npwain\n\u{1f44d}\u{1f3fd}cd\n"),
        (
            "<C-v>jyP",
            "|\u{1f469}\u{200d}\u{1f4bb}\u{1f469}\u{200d}\u{1f4bb}ab\npplain\n\u{1f44d}\u{1f3fd}cd\n",
        ),
        (
            "ylp",
            "\u{1f469}\u{200d}\u{1f4bb}|\u{1f469}\u{200d}\u{1f4bb}ab\nplain\n\u{1f44d}\u{1f3fd}cd\n",
        ),
        // A dot repeats the change for the same number of columns.
        ("<C-v>jdG.", "ab\nlain\n|cd\n"),
        ("vldjj.", "b\nplain\n|d\n"),
    ] {
        assert_eq!(run(text, keys), expected, "{keys}");
    }
}

/// Returns the line of the cursor and the first visible line, counted from 1.
fn lines(session: &mut Session) -> (usize, usize) {
    (session.place().0, session.editor.screen(24, 80).top + 1)
}

/// Vim 9.1 has the same lines in a window with 24 lines.
#[test]
fn the_view_scrolls_as_in_vim() {
    let text: Vec<_> = (1..=200).map(|line| line.to_string()).collect();
    let mut session = Session::new(&text.join("\n"), &table());
    assert_eq!(session.editor.screen(24, 80).rows.len(), 24);
    for (keys, expected) in [
        ("<C-d>", (13, 13)),
        ("j<C-d>", (26, 25)),
        ("<C-u>", (14, 13)),
        ("<C-e>", (14, 14)),
        ("3<C-e>", (17, 17)),
        ("5<C-y>", (17, 12)),
        ("zt", (17, 17)),
        ("Lzb", (40, 17)),
        ("H", (17, 17)),
        ("3L", (38, 17)),
        ("50Gzz", (50, 39)),
        ("M", (50, 39)),
        ("GH", (177, 177)),
        ("gg<C-f>", (23, 23)),
        ("2<C-f>", (67, 67)),
    ] {
        session.press(keys);
        assert_eq!(lines(&mut session), expected, "{keys}");
    }
}

/// Vim 9.1 has the same places in a window with 21 columns, with `linebreak` and with the space as the
/// only end of a word. The rows of the first line start at the columns 1, 20 and 41.
#[test]
fn g_moves_by_the_rows_of_a_wrapped_line() {
    const TEXT: &str = "one two three four five six seven eight nine ten\n\nelf";
    let mut session = Session::new(TEXT, &table());
    session.editor.set_size(24, 21);
    session.editor.screen(24, 21);
    for (keys, expected) in [
        ("gj", (1, 24)),
        ("gjgj", (1, 45)),
        ("gjgjgj", (2, 1)),
        ("gjgjgjgj", (3, 3)),
        ("3gj", (2, 1)),
        ("j", (2, 1)),
        ("jk", (1, 5)),
        ("gjj", (2, 1)),
        ("$gk", (1, 40)),
        ("$gkgk", (1, 19)),
        ("g<down>g<up>", (1, 5)),
        ("gj0", (1, 1)),
        ("gj$", (1, 48)),
    ] {
        session.press("gg5|");
        session.press(keys);
        assert_eq!(session.place(), expected, "{keys}");
    }
    for (keys, expected) in [
        ("dgj", "one  six seven eight nine ten\n\nelf"),
        ("gjdgk", "one  six seven eight nine ten\n\nelf"),
        ("vgjd", "one six seven eight nine ten\n\nelf"),
        ("Vgjd", "\nelf"),
        ("gjD", "one two three four five\n\nelf"),
        ("dj", "elf"),
    ] {
        session.press("gg5|");
        session.press(keys);
        assert_eq!(session.text(), expected, "{keys}");
        session.press("u");
    }
}

/// The names after `:` are the ones that Vim users type without a thought.
#[test]
fn the_names_after_a_colon_run_commands() {
    let mut session = Session::new("one", &table());
    session.press("x:w<RET>");
    assert!(session.calls.iter().any(|request| matches!(request.call, Call::Format { .. })));
    // The unsaved text is safe, also with an exclamation mark.
    for keys in [":q<RET>", ":q!<RET>", "ZQ"] {
        session.press("x");
        session.press(keys);
        assert!(session.bottom().ends_with("Quit anyway? (y/n) "), "{keys}: {}", session.bottom());
        session.press("n");
    }
    session.press(":e b.txt<RET>");
    let opens = |call: &Call| matches!(call, Call::Open { path, .. } if path.ends_with("b.txt"));
    assert!(session.calls.iter().any(|request| opens(&request.call)));
}

type Start = (usize, usize, usize, Vec<String>);
type End = (String, usize, usize, String);
