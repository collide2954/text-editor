//! The color values in a line, such as `#3584e4`, which are drawn on their own color.

use std::ops::Range;

use text_editor_plugin::Rgb;
use text_editor_protocol::{Kind, Span};

use crate::colors;

/// The cells of a color value in a row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Swatch {
    pub cells: Range<usize>,
    pub color: Rgb,
}

/// Returns the columns and the colors of the color values in a line. A comment has none, because
/// `#facade` and `#123456` can be a word and the number of an issue there.
pub fn swatches(line: &str, spans: &[Span]) -> Vec<(Range<usize>, Rgb)> {
    if !line.contains('#') && !line.contains("rgb") {
        return Vec::new();
    }
    let characters: Vec<char> = line.chars().collect();
    let mut found = Vec::new();
    let mut at = 0;
    while at < characters.len() {
        let before = at.checked_sub(1).and_then(|before| characters.get(before)).copied();
        let kind = colors::at(spans, at);
        let is_code = !matches!(kind, Some(Kind::Comment | Kind::Attribute));
        let is_start = before.is_none_or(|before| !is_part(before));
        let rest = &characters[at..];
        let value =
            (is_code && is_start).then(|| hex(rest, before, kind).or_else(|| decimal(rest)));
        if let Some((length, color)) = value.flatten() {
            found.push((at..at + length, color));
            at += length;
        } else {
            at += 1;
        }
    }
    found
}

/// Whether a color value cannot be next to this character, as in `&#123456;` or `a#abcdef`.
const fn is_part(character: char) -> bool {
    character.is_ascii_alphanumeric() || matches!(character, '_' | '-' | '&' | '#' | '/')
}

/// Reads a value such as `#3584e4`, and returns its length and its color. It ignores a last part
/// for the opacity. A short value such as `#fff` has to be a whole string or a constant,
/// because other text such as `#123` often has a different meaning.
fn hex(text: &[char], before: Option<char>, kind: Option<Kind>) -> Option<(usize, Rgb)> {
    let digits = text.strip_prefix(&['#'])?;
    let count = digits.iter().take_while(|digit| digit.is_ascii_hexdigit()).count();
    let after = digits.get(count).copied();
    if after.is_some_and(is_part) {
        return None;
    }
    let digit =
        |index: usize| digits.get(index)?.to_digit(16).and_then(|digit| u8::try_from(digit).ok());
    let is_quote = |character: Option<char>| matches!(character, Some('"' | '\'' | '`'));
    let is_value = kind == Some(Kind::Constant) || is_quote(before) && before == after;
    let pair = |start: usize| Some(digit(start)? * 16 + digit(start + 1)?);
    let color = match count {
        3 | 4 if is_value => Rgb(digit(0)? * 17, digit(1)? * 17, digit(2)? * 17),
        6 | 8 => Rgb(pair(0)?, pair(2)?, pair(4)?),
        _ => return None,
    };
    Some((count + 1, color))
}

/// Reads a value of CSS such as `rgb(53, 132, 228)` or `rgb(53 132 228 / 50%)`, and returns its
/// length and its color.
fn decimal(text: &[char]) -> Option<(usize, Rgb)> {
    let starts = |start: &str| text.iter().copied().take(start.len()).eq(start.chars());
    let start = ["rgb(", "rgba("].into_iter().find(|start| starts(start))?.len();
    let end = start + text[start..].iter().take(LONGEST).position(|character| *character == ')')?;
    let inner: String = text[start..end].iter().collect();
    let mut numbers = inner.split([',', ' ', '/']).filter(|number| !number.is_empty());
    let mut number = || numbers.next()?.parse::<u8>().ok();
    Some((end + 1, Rgb(number()?, number()?, number()?)))
}

/// The most characters between the parentheses of a color value.
const LONGEST: usize = 40;

#[cfg(test)]
mod tests {
    use text_editor_protocol::{Kind, Span};

    use super::{Rgb, swatches};

    const BLUE: Rgb = Rgb(0x35, 0x84, 0xe4);
    const NONE: [Rgb; 0] = [];

    /// Returns the colors in a line, of which the whole text has one kind.
    fn colors(line: &str, kind: Option<Kind>) -> Vec<Rgb> {
        let end = u32::try_from(line.chars().count()).unwrap_or(u32::MAX);
        let spans: Vec<Span> = kind.map(|kind| Span { start: 0, end, kind }).into_iter().collect();
        swatches(line, &spans).into_iter().map(|(_, color)| color).collect()
    }

    #[test]
    fn a_value_has_its_columns_and_its_color() {
        let line = "\u{e4} = \"#3584E4\", \"#3584e480\" rgb(53, 132, 228) rgba(53 132 228 / 50%)";
        let found = swatches(line, &[]);
        let texts: Vec<String> = found
            .iter()
            .map(|(columns, _)| line.chars().skip(columns.start).take(columns.len()).collect())
            .collect();
        assert_eq!(texts, ["#3584E4", "#3584e480", "rgb(53, 132, 228)", "rgba(53 132 228 / 50%)"]);
        assert!(found.iter().all(|(_, color)| *color == BLUE));
    }

    #[test]
    fn a_short_value_is_a_whole_string_or_a_constant() {
        let white = [Rgb(255, 255, 255)];
        assert_eq!(colors("'#fff'", Some(Kind::Text)), white);
        assert_eq!(colors("\"#ffff\"", None), white);
        assert_eq!(colors("#fff;", Some(Kind::Constant)), white);
        for line in ["#fff", "see \"#123 or", "'#fff\"", "\"#ff\"", "\"#fffff\""] {
            assert_eq!(colors(line, None), NONE, "{line}");
        }
    }

    #[test]
    fn other_text_is_not_a_color() {
        for line in [
            "#3584e4a",
            "#3584e",
            "#facades",
            "&#123456;",
            "issues#123456",
            "##123456",
            "/#abcdef",
            "#abcdef-top",
            "#[derive(Debug)]",
            "rgb(1, 2)",
            "rgb(256, 0, 0)",
            "rgb(red, 0, 0)",
            "argb(1, 2, 3)",
            "rgb(1, 2, 3",
            "#",
        ] {
            assert_eq!(colors(line, None), NONE, "{line}");
        }
        assert_eq!(colors("# 3584e4 and #3584e4", Some(Kind::Comment)), NONE);
    }
}
