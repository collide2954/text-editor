//! Text in cells. The editor counts the cells in the same way, so the pieces of a line fit together.

use std::str::Chars;

use unicode_segmentation::UnicodeSegmentation;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// Returns the width of a character in cells. A character that is not visible has the width of its
/// replacement.
fn width(character: char) -> usize {
    character.width().unwrap_or(1)
}

/// The characters of a string without tabs, each with its width in cells. An emoji of several
/// characters, such as a family, a flag or a hand with a skin color, is as wide as any other emoji.
/// Its first character has the whole width.
#[derive(Clone, Debug)]
pub struct Widths<'a> {
    rest: Chars<'a>,
    /// The number of next characters that belong to the emoji before them.
    joined: usize,
}

/// Returns the characters of a string without tabs, each with its width in cells.
pub fn widths(text: &str) -> Widths<'_> {
    Widths { rest: text.chars(), joined: 0 }
}

impl Iterator for Widths<'_> {
    type Item = (char, usize);

    fn next(&mut self) -> Option<Self::Item> {
        let text = self.rest.as_str();
        let character = self.rest.next()?;
        if let Some(joined) = self.joined.checked_sub(1) {
            self.joined = joined;
            return Some((character, 0));
        }
        if !starts_with_joined(self.rest.as_str()) {
            return Some((character, width(character)));
        }
        let letter = text.graphemes(true).next().unwrap_or_default();
        self.joined = letter.chars().count().saturating_sub(1);
        Some((character, letter.width()))
    }
}

/// Whether the first character of a string can change the width of the one before it. This is a joiner, a
/// skin color, the second half of a flag, or the choice between an emoji and a plain sign.
fn starts_with_joined(text: &str) -> bool {
    let joins = |character| {
        matches!(character,
            '\u{200d}' | '\u{fe0e}' | '\u{fe0f}' | '\u{1f1e6}'..='\u{1f1ff}' | '\u{1f3fb}'..='\u{1f3ff}')
    };
    // A long line is read at each key, and few characters start with one of these bytes.
    matches!(text.as_bytes().first(), Some(0xe2 | 0xef | 0xf0)) && text.starts_with(joins)
}

/// Returns the width of a string without tabs, in cells.
pub fn length(text: &str) -> usize {
    widths(text).map(|(_, cells)| cells).sum()
}

/// Truncates the end of a string that is wider than `cells`, and adds an ellipsis.
pub fn cut(text: &str, cells: usize) -> String {
    if length(text) <= cells {
        return text.to_owned();
    }
    let mut used = 1;
    let fitting = widths(text).take_while(|(_, own)| {
        used += own;
        used <= cells
    });
    let mut start: String = fitting.map(|(character, _)| character).collect();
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
    let (mut used, mut next) = (0, 0);
    let mut space = None;
    for (character, own) in widths(text) {
        let at = next;
        next += character.len_utf8();
        used += own;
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
            ("ab\u{1f469}\u{200d}\u{1f680}c", 3, &["ab", "\u{1f469}\u{200d}\u{1f680}c"]),
            // Two flags and a single half of one.
            (
                "\u{1f1e9}\u{1f1ea}\u{1f1eb}\u{1f1f7}\u{1f1e9}",
                3,
                &["\u{1f1e9}\u{1f1ea}", "\u{1f1eb}\u{1f1f7}\u{1f1e9}"],
            ),
            ("", 4, &[""]),
        ];
        for (text, cells, lines) in cases {
            assert_eq!(wrap(text, cells), lines, "{text:?} in {cells}");
        }
    }

    #[test]
    fn an_emoji_of_several_characters_is_as_wide_as_one() {
        for (emoji, cells) in [
            // A family, a hand with a skin color, an astronaut with one and a bear with snow.
            ("\u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}", 2),
            ("\u{1f44d}\u{1f3fd}", 2),
            ("\u{1f469}\u{1f3fd}\u{200d}\u{1f680}", 2),
            ("\u{1f43b}\u{200d}\u{2744}\u{fe0f}", 2),
            // Flags and a key.
            ("\u{1f1e9}\u{1f1ea}", 2),
            ("\u{1f3f3}\u{fe0f}\u{200d}\u{1f308}", 2),
            ("1\u{fe0f}\u{20e3}", 2),
            // A heart as an emoji and as a sign.
            ("\u{2764}\u{fe0f}", 2),
            ("\u{2764}", 1),
            // A joiner between two letters, and one without a character before it.
            ("\u{915}\u{94d}\u{200d}\u{937}", 2),
            ("\u{200d}", 0),
        ] {
            assert_eq!(length(emoji), cells, "{emoji:?}");
            let text = format!("a{emoji}b");
            let all: Vec<_> = widths(&text).collect();
            assert_eq!(
                (all.len(), all[0], all[all.len() - 1]),
                (text.chars().count(), ('a', 1), ('b', 1))
            );
            assert_eq!(all.iter().map(|(_, cells)| cells).sum::<usize>(), cells + 2, "{emoji:?}");
        }
        let [woman, rocket] = ['\u{1f469}', '\u{1f680}'];
        let all: Vec<_> = widths("\u{1f469}\u{200d}\u{1f680}\u{1f680}").collect();
        assert_eq!(all, [(woman, 2), ('\u{200d}', 0), (rocket, 0), (rocket, 2)]);
        let [d, e] = ['\u{1f1e9}', '\u{1f1ea}'];
        let all: Vec<_> = widths("a\u{1f1e9}\u{1f1ea}\u{1f1e9}\u{1f1ea}\u{1f1e9}").collect();
        assert_eq!(all, [('a', 1), (d, 2), (e, 0), (d, 2), (e, 0), (d, 1)]);
    }

    #[test]
    fn a_long_text_ends_with_an_ellipsis() {
        for (text, cells, short) in [
            ("abc", 3, "abc"),
            ("abcd", 3, "ab\u{2026}"),
            ("\u{6f22}\u{5b57}\u{6f22}", 4, "\u{6f22}\u{2026}"),
            ("\u{1f469}\u{200d}\u{1f680}abc", 3, "\u{1f469}\u{200d}\u{1f680}\u{2026}"),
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
