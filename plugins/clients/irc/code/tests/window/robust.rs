//! Random messages and keys.

use proptest::prelude::*;

use crate::irc::Irc;

const KEYS: [&str; 24] = [
    "RET",
    "TAB",
    "n",
    "p",
    "j",
    "k",
    "a",
    "e",
    "D",
    "c",
    "t",
    "y",
    "/",
    "#",
    "C-g",
    "C-c C-c",
    "M-<",
    "M->",
    "C-a C-k",
    "C-x b * i r c * RET",
    "C-x b RET",
    "C-x k RET",
    "M-x i r c RET",
    "DEL",
];

fn message() -> impl Strategy<Value = String> {
    let source = prop::sample::select(vec!["", ":ada!a@a ", ":ben!b@b ", ":irc.example.org "]);
    let command = prop::sample::select(vec![
        "PRIVMSG", "NOTICE", "JOIN", "PART", "QUIT", "NICK", "TOPIC", "KICK", "INVITE", "353",
        "366", "332", "433", "ERROR", "MODE", "AWAY", "001",
    ]);
    let target = prop::sample::select(vec!["#rust", "ada", "ben", "#two", ""]);
    let text = "([\\x01-\\x09\\x0b\\x0c\\x0e-\\x1f]|\\p{Cf}|\\PC|ada){0,80}";
    (source, command, target, text)
        .prop_map(|(source, command, target, text)| format!("{source}{command} {target} :{text}"))
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn nothing_from_a_server_breaks_the_window(
        steps in prop::collection::vec(prop_oneof![
            message(),
            prop::sample::select(&KEYS[..]).prop_map(|keys| format!("press {keys}")),
        ], 1..40),
        width in 1..90_usize,
    ) {
        let mut irc = Irc::with_channel("");
        irc.resize(9, width);
        for step in steps {
            match step.strip_prefix("press ") {
                Some(keys) => irc.press(keys),
                None if irc.open.is_empty() => irc.wait(120),
                None => irc.server(&step),
            }
            for row in irc.draw() {
                for piece in &row.pieces {
                    let moves = piece.text.chars().any(text_editor_interface::text::moves_text);
                    prop_assert!(!moves, "{piece:?}");
                }
            }
        }
    }
}
