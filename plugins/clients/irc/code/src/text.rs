//! The text of messages, which other people can write in any form.

use text_editor_interface::text;
use unicode_segmentation::UnicodeSegmentation;

use crate::server::CaseMapping;

/// The number of characters that one position of the text can have, with all of its accents. The
/// longest emoji has 10.
const LONGEST_CLUSTER: usize = 16;

/// Removes the formatting codes, the characters that change the direction of the text, and those
/// that are not visible. Other control characters are replaced.
pub fn plain(text: &str) -> String {
    let text = text::plain_name(&without_codes(text)).replace(is_invisible, "");
    let clusters = text.graphemes(true);
    clusters.flat_map(|cluster| cluster.chars().take(LONGEST_CLUSTER)).collect()
}

/// Returns a name in one line, without the characters that only join others. With them, two different
/// names could look the same.
pub fn plain_name(name: &str) -> String {
    plain(name).chars().filter(|character| !matches!(character, '\u{200c}' | '\u{200d}')).collect()
}

fn without_codes(text: &str) -> String {
    let mut plain = String::with_capacity(text.len());
    let mut rest = text.chars();
    while let Some(character) = rest.next() {
        match character {
            // Bold, italic, underlined, struck through, monospace, reversed and the end of all.
            '\u{2}' | '\u{1d}' | '\u{1f}' | '\u{1e}' | '\u{11}' | '\u{16}' | '\u{f}' => {}
            '\u{3}' => rest = after_colors(rest.as_str(), 1, 2, |digit| digit.is_ascii_digit()),
            '\u{4}' => rest = after_colors(rest.as_str(), 6, 6, |digit| digit.is_ascii_hexdigit()),
            _ => plain.push(character),
        }
    }
    plain
}

/// Returns the text after the color of the text and the optional one of the background.
fn after_colors(
    text: &str,
    least: usize,
    most: usize,
    is_digit: fn(char) -> bool,
) -> std::str::Chars<'_> {
    let color = |text: &str| {
        let count = text.chars().take(most).take_while(|character| is_digit(*character)).count();
        (count >= least).then_some(count)
    };
    let Some(first) = color(text) else { return text.chars() };
    let rest = &text[first..];
    match rest.strip_prefix(',').and_then(color) {
        Some(second) => rest[1 + second..].chars(),
        None => rest.chars(),
    }
}

/// Whether a character is not visible, without those that change the direction of the text. The two
/// characters that join others are not included, because Persian and many emoji need them.
fn is_invisible(character: char) -> bool {
    matches!(character,
        '\u{ad}' | '\u{34f}' | '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}'
        | '\u{180b}'..='\u{180f}' | '\u{200b}' | '\u{2060}'..='\u{2065}'
        | '\u{206a}'..='\u{206f}' | '\u{3164}' | '\u{feff}' | '\u{ffa0}' | '\u{fff0}'..='\u{fffb}'
        | '\u{e0000}'..='\u{e0fff}')
}

/// Splits a string into parts with at most `limit` bytes. A part ends between two words if possible,
/// and otherwise between two characters.
pub fn split(text: &str, limit: usize) -> Vec<&str> {
    let limit = limit.max(4);
    let mut parts = Vec::new();
    let mut rest = text;
    while rest.len() > limit {
        let most = rest.floor_char_boundary(limit);
        // The space after the last word is not a part of the next message.
        let space = rest.as_bytes()[..=most].iter().rposition(|byte| *byte == b' ');
        if let Some(space) = space.filter(|space| *space > limit / 2) {
            parts.push(&rest[..space]);
            rest = &rest[space + 1..];
            continue;
        }
        let ends = rest.grapheme_indices(true).map(|(start, _)| start);
        let end = ends.take_while(|end| *end <= limit).last().filter(|end| *end > 0);
        let (part, after) = rest.split_at(end.unwrap_or(most));
        parts.push(part);
        rest = after;
    }
    if !rest.is_empty() || parts.is_empty() {
        parts.push(rest);
    }
    parts
}

/// Returns the text of an action, which `/me` sends.
pub fn action(text: &str) -> Option<&str> {
    let text = text.strip_prefix("\u{1}ACTION")?;
    let text = text.strip_suffix('\u{1}').unwrap_or(text);
    text.is_empty().then_some(text).or_else(|| text.strip_prefix(' '))
}

/// Whether a message is a request to the program of the user, or the answer to one.
pub fn is_request(text: &str) -> bool {
    text.starts_with('\u{1}') && action(text).is_none()
}

/// Whether a text contains a nick as a whole word.
pub fn mentions(text: &str, nick: &str, mapping: CaseMapping) -> bool {
    let is_part =
        |character: char| character.is_alphanumeric() || "-_[]\\`^{}|".contains(character);
    let (text, nick) = (mapping.fold(text), mapping.fold(nick));
    !nick.is_empty()
        && text.match_indices(&nick).any(|(start, _)| {
            !text[..start].ends_with(is_part) && !text[start + nick.len()..].starts_with(is_part)
        })
}

/// Hides the password in a command of the user for a service such as `NickServ`.
pub fn without_password(target: &str, text: &str) -> Option<String> {
    const SERVICES: [&str; 8] =
        ["nickserv", "userserv", "authserv", "chanserv", "bouncerserv", "q", "x", "l"];
    const COMMANDS: [&str; 13] = [
        "identify", "id", "login", "auth", "register", "ghost", "recover", "release", "regain",
        "pass", "newpass", "group", "drop",
    ];
    let service = target.split('@').next().unwrap_or_default().to_ascii_lowercase();
    if !SERVICES.contains(&service.as_str()) && !service.starts_with('*') {
        return None;
    }
    let mut words = text.split_whitespace();
    let command = words.next()?;
    let has_more = words.next().is_some();
    if has_more && COMMANDS.contains(&command.to_ascii_lowercase().as_str()) {
        return Some(format!("{command} (hidden)"));
    }
    // Such as `set password cat` and `network create -pass cat`.
    let mut end = 0;
    for word in text.split_inclusive(char::is_whitespace) {
        end += word.len();
        if word.to_ascii_lowercase().contains("pass") {
            return (end < text.len()).then(|| format!("{} (hidden)", text[..end].trim_end()));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn formatting_codes_are_removed() {
        assert_eq!(plain("\u{2}bold\u{f} \u{1d}i\u{1d}\u{1f}u\u{1e}s\u{11}m\u{16}r"), "bold iusmr");
        assert_eq!(plain("\u{3}04,12red\u{3} 5\u{3}5,x \u{3}123"), "red 5,x 3");
        assert_eq!(plain("\u{4}ff0000,00FF00a\u{4}ff00b"), "aff00b");
    }

    #[test]
    fn no_character_of_a_message_moves_or_hides_the_rest() {
        assert_eq!(
            plain("a\u{1b}[2J\tb\u{202e}c\u{200b}d\u{e0041}\u{7f}"),
            "a\u{fffd}[2J bcd\u{fffd}"
        );
        let family = "\u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}";
        assert_eq!(plain(family), family);
        assert_eq!(plain_name("a\u{200d}da\u{2028}b"), "ada b");
        assert_eq!(plain(&format!("e{}", "\u{301}".repeat(500))).chars().count(), 16);
    }

    #[test]
    fn a_long_text_is_split_between_words() {
        assert_eq!(split("one two three", 8), ["one two", "three"]);
        assert_eq!(split("one two three", 7), ["one two", "three"]);
        assert_eq!(split("a bcdefghi", 6), ["a bcde", "fghi"], "a short part wastes a message");
        assert_eq!(split("", 8), [""]);
        assert_eq!(split("\u{e9}\u{e9}\u{e9}", 5), ["\u{e9}\u{e9}", "\u{e9}"]);
        let flags = "\u{1f1e9}\u{1f1ea}\u{1f1eb}\u{1f1f7}";
        assert_eq!(split(flags, 13), ["\u{1f1e9}\u{1f1ea}", "\u{1f1eb}\u{1f1f7}"]);
    }

    #[test]
    fn an_action_is_the_only_known_request() {
        assert_eq!(action("\u{1}ACTION waves\u{1}"), Some("waves"));
        assert_eq!(action("\u{1}ACTION waves"), Some("waves"));
        assert_eq!(action("\u{1}ACTION\u{1}"), Some(""));
        assert_eq!(action("\u{1}ACTIONS\u{1}"), None);
        assert!(is_request("\u{1}VERSION\u{1}"));
        assert!(!is_request("\u{1}ACTION waves\u{1}") && !is_request("hi"));
    }

    #[test]
    fn a_mention_is_a_whole_word() {
        let is_mention = |text| mentions(text, "Ada[m]", CaseMapping::Rfc1459);
        for text in ["ada[m]", "hi ADA{M}!", "ada[m]: hi", "x (@ada[m])", "xada[m] ada[m]"] {
            assert!(is_mention(text), "{text}");
        }
        for text in ["ada", "ada[m]_", "xada[m]", "\u{e9}ada[m]", ""] {
            assert!(!is_mention(text), "{text}");
        }
        assert!(!mentions("a", "", CaseMapping::Ascii));
    }

    #[test]
    fn a_password_for_a_service_is_hidden() {
        for (target, text, hidden) in [
            ("NickServ", "IDENTIFY ada cat", "IDENTIFY (hidden)"),
            ("nickserv@services.example", "ghost ada cat", "ghost (hidden)"),
            ("NickServ", "set password cat", "set password (hidden)"),
            (
                "BouncerServ",
                "network create -addr a -pass cat",
                "network create -addr a -pass (hidden)",
            ),
            ("*controlpanel", "Set Password ada cat", "Set Password (hidden)"),
        ] {
            assert_eq!(without_password(target, text).as_deref(), Some(hidden));
        }
        for (target, text) in [("NickServ", "help"), ("NickServ", "identify"), ("ben", "id cat")] {
            assert_eq!(without_password(target, text), None, "{text}");
        }
    }

    proptest! {
        #[test]
        fn no_text_shows_a_control_character(text in "([\\x00-\\x1f]|[0-9,a-f]|\\PC|\\p{Cf}){0,60}") {
            let plain = plain(&text);
            prop_assert!(!plain.contains(char::is_control));
            prop_assert!(!plain.contains(is_invisible) && !plain.contains(text::moves_text));
        }

        #[test]
        fn no_part_is_too_long_and_no_character_is_lost(text in "(\\PC{0,9} ?){0,40}", limit in 4..200_usize) {
            let parts = split(&text, limit);
            prop_assert!(parts.iter().all(|part| part.len() <= limit));
            let without = |text: &str| text.replace(' ', "");
            prop_assert_eq!(without(&parts.concat()), without(&text));
        }

        #[test]
        fn no_input_causes_a_panic(text in "\\PC{0,30}", nick in "\\PC{0,3}") {
            let _ = mentions(&text, &nick, CaseMapping::Rfc1459);
            let _ = without_password("NickServ", &text);
            let _ = action(&format!("\u{1}ACTION{text}"));
        }
    }
}
