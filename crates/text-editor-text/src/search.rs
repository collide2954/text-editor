use std::ops::Range;

use regex::{Error, Regex, RegexBuilder};

use crate::Text;

/// The input of a search, which is plain text or a regular expression. An uppercase letter in the
/// input makes the search case-sensitive.
#[derive(Clone, Debug)]
pub struct Query {
    regex: Regex,
    input: String,
    is_regex: bool,
}

impl PartialEq for Query {
    fn eq(&self, other: &Self) -> bool {
        (&self.input, self.is_regex) == (&other.input, other.is_regex)
    }
}

impl Eq for Query {}

/// A match with the text of its groups, for a replacement.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Match {
    pub range: Range<usize>,
    /// The text of the whole match and of each group.
    groups: Vec<String>,
}

impl Match {
    /// Returns the text of a group, or of the whole match for 0. A group that is not in the match is
    /// empty.
    pub fn group(&self, group: usize) -> &str {
        self.groups.get(group).map_or("", String::as_str)
    }
}

impl Query {
    /// Compiles the input. The error is one line for the minibuffer.
    pub fn new(input: &str, is_regex: bool) -> Result<Self, String> {
        let pattern = if is_regex { input } else { &regex::escape(input) };
        let mut builder = RegexBuilder::new(pattern);
        builder.multi_line(true).case_insensitive(!Self::is_case_sensitive(input, is_regex));
        let regex = builder.build().map_err(|error| explain(&error))?;
        Ok(Self { regex, input: input.to_owned(), is_regex })
    }

    pub fn input(&self) -> &str {
        &self.input
    }

    pub const fn is_regex(&self) -> bool {
        self.is_regex
    }

    /// Whether the search is case-sensitive.
    pub fn is_exact(&self) -> bool {
        Self::is_case_sensitive(&self.input, self.is_regex)
    }

    /// Returns the number of a group from its number or its name, if the query has it.
    pub fn group(&self, name: &str) -> Option<usize> {
        match name.parse() {
            Ok(number) => Some(number).filter(|number| *number < self.regex.captures_len()),
            Err(_) => self.regex.capture_names().position(|own| own == Some(name)),
        }
    }

    /// Whether the input has an uppercase letter. In a regular expression, a letter after a backslash
    /// does not count, because `\S` is a character class.
    pub fn is_case_sensitive(input: &str, is_regex: bool) -> bool {
        let mut characters = input.chars();
        while let Some(character) = characters.next() {
            if is_regex && character == '\\' {
                characters.next();
            } else if character.is_uppercase() {
                return true;
            }
        }
        false
    }

    /// Escapes a string, so that a regular expression matches it literally.
    pub fn escape(text: &str) -> String {
        regex::escape(text)
    }

    /// Returns the matches in a string as ranges of bytes, in the same order as [`Query::find`].
    pub fn find_bytes(&self, text: &str) -> impl Iterator<Item = Range<usize>> {
        let found = self.regex.find_iter(text).filter(|found| !found.is_empty());
        found.map(|found| found.range())
    }

    /// Returns the positions of all matches in ascending order, without overlaps and without empty
    /// matches.
    pub fn find(&self, text: &Text) -> Vec<Range<usize>> {
        let text = text.to_string();
        let mut position_of = positions(&text);
        self.find_bytes(&text)
            .map(|found| position_of(found.start)..position_of(found.end))
            .collect()
    }

    /// Returns the matches inside the ranges, which are in ascending order and do not overlap. At the end
    /// of a range, a match can be shorter than in the whole document.
    pub fn find_in(&self, text: &Text, ranges: &[Range<usize>]) -> Vec<Range<usize>> {
        let mut found = Vec::new();
        self.each_in(text, ranges, |_, _, range| found.push(range));
        found
    }

    /// Returns the same matches as [`Query::find_in`] with the text of their groups.
    pub fn matches_in(&self, text: &Text, ranges: &[Range<usize>]) -> Vec<Match> {
        let mut found = Vec::new();
        self.each_in(text, ranges, |text, start, range| {
            let groups = self.regex.captures_at(text, start);
            let text_of = |group: Option<regex::Match<'_>>| {
                group.map_or_default(|group| group.as_str().to_owned())
            };
            let groups = groups.map_or_default(|groups| groups.iter().map(text_of).collect());
            found.push(Match { range, groups });
        });
        found
    }

    /// Calls `add` for each match inside the ranges, with the string that was searched and the first byte
    /// of the match there.
    fn each_in(
        &self,
        text: &Text,
        ranges: &[Range<usize>],
        mut add: impl FnMut(&str, usize, Range<usize>),
    ) {
        let ends = ranges.iter().map(|range| [range.start, range.end].map(|end| text.byte(end)));
        let ends: Vec<_> = ends.collect();
        let text = text.to_string();
        let mut position_of = positions(&text);
        // The first match from `at` on. For the next ranges it is often still the first one, so each part
        // of the document is searched only once.
        let mut next: Option<Range<usize>> = None;
        for [start, end] in ends {
            let mut at = start;
            while at < end {
                let first = next.take_if(|next| next.start >= at).unwrap_or_else(|| {
                    let found = self.regex.find_at(&text, at);
                    found.map_or(usize::MAX..usize::MAX, |found| found.range())
                });
                next = Some(first.clone());
                if first.start >= end {
                    break;
                }
                let is_inside = first.end <= end;
                let text = if is_inside { text.as_str() } else { &text[..end] };
                let shorter = || self.regex.find_at(text, first.start).map(|found| found.range());
                let Some(found) = (if is_inside { Some(first.clone()) } else { shorter() }) else {
                    break;
                };
                at = found.end;
                if found.is_empty() {
                    at += text[at..].chars().next().map_or(1, char::len_utf8);
                    continue;
                }
                add(text, found.start, position_of(found.start)..position_of(found.end));
            }
        }
    }
}

/// Returns a function that converts ascending positions in bytes to positions in characters.
pub fn positions(text: &str) -> impl FnMut(usize) -> usize {
    let (mut byte, mut position) = (0, 0);
    move |next| {
        position += text[byte..next].chars().count();
        byte = next;
        position
    }
}

fn explain(error: &Error) -> String {
    match error {
        Error::Syntax(text) => {
            // The lines before the reason show the position in the pattern.
            let reason = text.rsplit("error: ").next().unwrap_or_default().trim();
            let mut characters = reason.chars();
            let first = characters.next().map(|first| first.to_ascii_uppercase());
            first.into_iter().chain(characters).collect()
        }
        Error::CompiledTooBig(_) => "The input is too large".into(),
        _ => "The regular expression is invalid".into(),
    }
}
