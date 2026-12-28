//! The new text for the matches of a search.

use crate::{Match, Query};

/// A part of the new text.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Part {
    Text(String),
    /// The number of a group in the regular expression, or 0 for the whole match.
    Group(usize),
}

/// The new text for each match of a query. For a regular expression, `$1` stands for the first group,
/// `$0` for the match, `${name}` for a named group and `$$` for a dollar sign. `\1`, `\&`, `\n`, `\t`
/// and `\\` also have their usual meaning.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Replacement {
    parts: Vec<Part>,
    /// Whether the new text takes over the capitals of the match.
    follows_capitals: bool,
}

impl Replacement {
    /// Reads the new text for a query. The error is one line for the minibuffer.
    pub fn new(input: &str, query: &Query) -> Result<Self, String> {
        if query.is_regex() {
            return Ok(Self { parts: parts(input, query)?, follows_capitals: false });
        }
        let is_lowercase = !input.chars().any(char::is_uppercase);
        let follows_capitals = is_lowercase && !query.is_exact();
        Ok(Self { parts: vec![Part::Text(input.to_owned())], follows_capitals })
    }

    /// Returns the new text for a match.
    pub fn for_match(&self, found: &Match) -> String {
        let parts = self.parts.iter().map(|part| match part {
            Part::Text(text) => text.as_str(),
            Part::Group(group) => found.group(*group),
        });
        let text = parts.collect::<String>();
        if self.follows_capitals { with_capitals_of(found.group(0), &text) } else { text }
    }
}

/// Reads the groups and the escaped characters in the new text for a regular expression.
fn parts(input: &str, query: &Query) -> Result<Vec<Part>, String> {
    let mut parts = Vec::new();
    let mut text = String::new();
    let mut rest = input;
    while let Some(first) = rest.chars().next() {
        rest = &rest[first.len_utf8()..];
        let second = rest.chars().next().filter(|_| matches!(first, '$' | '\\'));
        let (group, length) = match (first, second) {
            ('$', Some('{')) if rest.contains('}') => {
                let name = rest[1..].split('}').next().unwrap_or_default();
                (query.group(name).ok_or_else(|| missing(name))?, name.len() + 2)
            }
            ('$' | '\\', Some(digit)) if digit.is_ascii_digit() => {
                let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
                // `$10` is the group 1 before a zero if there are fewer than 10 groups.
                let longest = (1..=digits)
                    .rev()
                    .find_map(|length| query.group(&rest[..length]).map(|group| (group, length)));
                longest.ok_or_else(|| missing(&rest[..digits]))?
            }
            ('\\', Some('&')) => (0, 1),
            _ => {
                let escaped = match (first, second) {
                    ('$', Some('$')) => Some('$'),
                    ('\\', Some('n')) => Some('\n'),
                    ('\\', Some('t')) => Some('\t'),
                    ('\\', Some('\\')) => Some('\\'),
                    _ => None,
                };
                text.push(escaped.unwrap_or(first));
                rest = &rest[usize::from(escaped.is_some())..];
                continue;
            }
        };
        rest = &rest[length..];
        parts.push(Part::Text(std::mem::take(&mut text)));
        parts.push(Part::Group(group));
    }
    parts.push(Part::Text(text));
    parts.retain(|part| !matches!(part, Part::Text(text) if text.is_empty()));
    Ok(parts)
}

fn missing(group: &str) -> String {
    format!("Group {group} is not in the search")
}

/// Writes a lowercase text in capitals if the match has only capitals, or else with a capital at the
/// start if the match starts with one.
fn with_capitals_of(found: &str, text: &str) -> String {
    let letters = || found.chars().filter(|letter| letter.is_uppercase() || letter.is_lowercase());
    if !letters().next().is_some_and(char::is_uppercase) {
        return text.to_owned();
    }
    if letters().count() > 1 && letters().all(char::is_uppercase) {
        return text.to_uppercase();
    }
    let first = text.char_indices().find(|(_, letter)| letter.is_lowercase());
    first.map_or_else(
        || text.to_owned(),
        |(at, letter)| {
            let end = at + letter.len_utf8();
            format!("{}{}{}", &text[..at], letter.to_uppercase(), &text[end..])
        },
    )
}

#[cfg(test)]
mod tests {
    use super::Replacement;
    use crate::{Query, Text};

    /// Replaces all matches in a text.
    fn replaced(text: &str, input: &str, is_regex: bool, new: &str) -> Result<String, String> {
        let query = Query::new(input, is_regex)?;
        let new = Replacement::new(new, &query)?;
        let mut result = Text::from(text);
        for found in query
            .matches_in(&Text::from(text), std::slice::from_ref(&(0..text.chars().count())))
            .iter()
            .rev()
        {
            result.replace(found.range.clone(), &new.for_match(found));
        }
        Ok(result.to_string())
    }

    #[test]
    fn a_lowercase_text_takes_over_capitals() {
        let text = "foo Foo FOO fOo -Foo F";
        assert_eq!(replaced(text, "foo", false, "bar").unwrap(), "bar Bar BAR bar -Bar F");
        assert_eq!(replaced(text, "-foo", false, "-bar").unwrap(), "foo Foo FOO fOo -Bar F");
        assert_eq!(replaced("F f", "f", false, "gh").unwrap(), "Gh gh");
        assert_eq!(replaced("Élan", "élan", false, "épée").unwrap(), "Épée");
        assert_eq!(replaced("Foo", "foo", false, "1 2").unwrap(), "1 2");
    }

    #[test]
    fn a_text_with_a_capital_stays_as_written() {
        assert_eq!(replaced("foo Foo", "foo", false, "Bar").unwrap(), "Bar Bar");
        assert_eq!(replaced("foo Foo", "Foo", false, "bar").unwrap(), "foo bar");
        assert_eq!(replaced("foo Foo", "foo", true, "bar").unwrap(), "bar bar");
    }

    #[test]
    fn plain_text_has_no_groups() {
        assert_eq!(replaced("a", "a", false, r"$0\n$1").unwrap(), r"$0\n$1");
    }

    #[test]
    fn a_regular_expression_has_groups() {
        let swap = |new| replaced("key = value", r"(\w+) = (?<own>\w+)", true, new).unwrap();
        assert_eq!(swap("$2 = $1"), "value = key");
        assert_eq!(swap(r"\2 = \1"), "value = key");
        assert_eq!(swap("${own}s, ${1}s, $10"), "values, keys, key0");
        assert_eq!(swap(r"<$0> <\&>"), "<key = value> <key = value>");
        assert_eq!(swap(r"$$1 \\1 $ $x \d \"), r"$1 \1 $ $x \d \");
        assert_eq!(swap(r"$1\n\t$2"), "key\n\tvalue");
    }

    #[test]
    fn a_group_without_a_match_is_empty() {
        assert_eq!(replaced("ac", "a(b)?c", true, "<$1>").unwrap(), "<>");
    }

    #[test]
    fn a_missing_group_is_a_problem() {
        let problem = |new| replaced("ab", "(a)b", true, new).unwrap_err();
        assert_eq!(problem("$2"), "Group 2 is not in the search");
        assert_eq!(problem("${name}"), "Group name is not in the search");
    }
}
