//! Text in cells. The editor counts the cells in the same way, so the pieces of a line fit together.

use unicode_width::UnicodeWidthChar;

/// Returns the width of a character in cells. A character that is not visible has the width of its
/// replacement.
pub fn width(character: char) -> usize {
    character.width().unwrap_or(1)
}

/// Returns the width of a string without tabs, in cells.
pub fn length(text: &str) -> usize {
    text.chars().map(width).sum()
}

/// Truncates the end of a string that is wider than `cells`, and adds an ellipsis.
pub fn cut(text: &str, cells: usize) -> String {
    if length(text) <= cells {
        return text.to_owned();
    }
    let mut used = 1;
    let fitting = text.chars().take_while(|character| {
        used += width(*character);
        used <= cells
    });
    let mut start: String = fitting.collect();
    if cells > 0 {
        start.push('\u{2026}');
    }
    start
}

/// Wraps a string into lines with at most `cells` cells, at a space if possible.
pub fn wrap(text: &str, cells: usize) -> Vec<String> {
    let mut lines = Vec::new();
    for line in text.split('\n') {
        let mut rest = line.trim_end();
        loop {
            let (end, next) = first_line(rest, cells);
            lines.push(rest[..end].to_owned());
            if next >= rest.len() {
                break;
            }
            rest = &rest[next..];
        }
    }
    lines
}

/// Returns the end of the first line of a string, and the start of the next one.
fn first_line(text: &str, cells: usize) -> (usize, usize) {
    let mut used = 0;
    let mut space = None;
    for (at, character) in text.char_indices() {
        used += width(character);
        if used > cells && at > 0 {
            return match space {
                _ if character == ' ' => (at, at + 1),
                Some(space) => (space, space + 1),
                None => (at, at),
            };
        }
        if character == ' ' && !text[..at].trim_start().is_empty() {
            space = Some(at);
        }
    }
    (text.len(), text.len())
}

/// Whether a character is not visible, but changes the position or the direction of the text after
/// it. Another person can use it to show something else than the real text.
pub fn moves_text(character: char) -> bool {
    let is_mark = matches!(character,
        '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
    is_mark || character.is_control() || matches!(character, '\u{2028}' | '\u{2029}')
}

/// Removes the characters that change the direction of the text, and replaces control characters.
/// Only line breaks stay.
pub fn plain(text: &str) -> String {
    let shown = |character| match character {
        '\n' | '\u{2028}' | '\u{2029}' => Some('\n'),
        '\t' => Some(' '),
        '\r' => None,
        _ if character.is_control() => Some('\u{fffd}'),
        _ => Some(character).filter(|character| !moves_text(*character)),
    };
    text.chars().filter_map(shown).collect()
}

/// Returns a name from another person as one line.
pub fn plain_name(name: &str) -> String {
    plain(name).replace('\n', " ")
}

/// Formats a number of bytes in at most five characters, like `ls -h`.
pub fn short(size: u64) -> String {
    if size < 1024 {
        return size.to_string();
    }
    let mut tenths = u128::from(size) * 10;
    let mut unit = "";
    for next in ["k", "M", "G", "T", "P", "E"] {
        if tenths < 10_240 {
            break;
        }
        tenths = (tenths + 512) / 1024;
        unit = next;
    }
    if tenths < 100 {
        format!("{}.{}{unit}", tenths / 10, tenths % 10)
    } else {
        format!("{}{unit}", (tenths + 5) / 10)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_size_is_short() {
        for (size, text) in [
            (0, "0"),
            (1023, "1023"),
            (1024, "1.0k"),
            (10_188, "9.9k"),
            (10_239, "10k"),
            (1_048_000, "1023k"),
            (1_048_576, "1.0M"),
            (5_000_000_000, "4.7G"),
            (u64::MAX, "16E"),
        ] {
            assert_eq!(short(size), text, "{size}");
        }
    }

    #[test]
    fn a_text_breaks_at_a_space_where_there_is_one() {
        let cases = [
            ("one two three", 7, &["one two", "three"][..]),
            ("one two three", 8, &["one two", "three"]),
            ("abcdefgh ij", 4, &["abcd", "efgh", "ij"]),
            ("one\n\ntwo", 9, &["one", "", "two"]),
            ("  indented text", 8, &["  indent", "ed text"]),
            ("\u{6f22}\u{5b57}\u{6f22}", 4, &["\u{6f22}\u{5b57}", "\u{6f22}"]),
            ("", 4, &[""]),
        ];
        for (text, cells, lines) in cases {
            assert_eq!(wrap(text, cells), lines, "{text:?} in {cells}");
        }
    }

    #[test]
    fn a_long_text_ends_with_an_ellipsis() {
        for (text, cells, short) in [
            ("abc", 3, "abc"),
            ("abcd", 3, "ab\u{2026}"),
            ("\u{6f22}\u{5b57}\u{6f22}", 4, "\u{6f22}\u{2026}"),
            ("ab", 1, "\u{2026}"),
            ("ab", 0, ""),
        ] {
            assert_eq!(cut(text, cells), short, "{text:?} in {cells}");
        }
    }

    #[test]
    fn no_character_of_a_message_moves_the_rest() {
        assert_eq!(plain("a\u{1b}[2J\tb\u{202e}c\r\nd"), "a\u{fffd}[2J bc\nd");
        assert_eq!(plain_name("a\u{2029}b\nc\u{200f}"), "a b c");
    }
}
