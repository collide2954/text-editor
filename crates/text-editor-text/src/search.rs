use std::ops::Range;

use regex::{Error, Regex, RegexBuilder};

use crate::Text;

/// The input of a search, which is plain text or a regular expression. An uppercase letter in the
/// input makes the search case-sensitive.
#[derive(Clone, Debug)]
pub struct Query {
    regex: Regex,
}

impl Query {
    /// Compiles the input. The error is one line for the minibuffer.
    pub fn new(input: &str, is_regex: bool) -> Result<Self, String> {
        let pattern = if is_regex { input } else { &regex::escape(input) };
        let mut builder = RegexBuilder::new(pattern);
        builder.multi_line(true).case_insensitive(!Self::is_case_sensitive(input, is_regex));
        Ok(Self { regex: builder.build().map_err(|error| explain(&error))? })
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

    /// Returns the positions of all matches in ascending order, without overlaps and without empty
    /// matches.
    pub fn find(&self, text: &Text) -> Vec<Range<usize>> {
        let text = text.to_string();
        let (mut byte, mut position) = (0, 0);
        // Counts the characters since the last call, because the regex reports bytes.
        let mut position_of = |next: usize| {
            position += text[byte..next].chars().count();
            byte = next;
            position
        };
        let found = self.regex.find_iter(&text).filter(|found| !found.is_empty());
        found.map(|found| position_of(found.start())..position_of(found.end())).collect()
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
