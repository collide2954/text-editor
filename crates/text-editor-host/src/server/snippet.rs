//! LSP snippet syntax: tab stops, placeholders and choices.

use std::ops::Range;

/// Maximum nesting depth of placeholders. Deeper ones are kept as plain text.
const DEPTH: usize = 16;

#[derive(Debug, PartialEq, Eq)]
pub struct Snippet {
    pub text: String,
    /// The ranges of the tab stops in their order, as character offsets. The last one is the final
    /// position of the cursor.
    pub stops: Vec<Range<usize>>,
}

/// Parses a snippet such as `add(${1:one}, ${2:two})$0`. This never fails: a `$` without a number
/// or a variable name is kept as plain text.
pub fn parse(source: &str) -> Snippet {
    let mut parser = Parser { rest: source, text: String::new(), length: 0, stops: Vec::new() };
    parser.read(0);
    let end = parser.length..parser.length;
    // Tab stop 0 is the last one.
    parser.stops.sort_by_key(|(number, _)| number.wrapping_sub(1));
    if parser.stops.last().is_none_or(|(number, _)| *number != 0) {
        parser.stops.push((0, end));
    }
    let stops = parser.stops.into_iter().map(|(_, range)| range).collect();
    Snippet { text: parser.text, stops }
}

struct Parser<'a> {
    rest: &'a str,
    text: String,
    length: usize,
    stops: Vec<(u32, Range<usize>)>,
}

impl<'a> Parser<'a> {
    /// Reads to the end, or to the `}` that closes the enclosing placeholder.
    fn read(&mut self, depth: usize) {
        while let Some(c) = self.next() {
            match c {
                '}' if depth > 0 => return,
                '\\' => {
                    let c = self.escaped("$}\\").unwrap_or(c);
                    self.push(c);
                }
                '$' => self.read_place(depth),
                c => self.push(c),
            }
        }
    }

    fn read_place(&mut self, depth: usize) {
        let has_bracket = depth < DEPTH && self.eat('{');
        let digits = self.take_while(|c| c.is_ascii_digit());
        let number = (!digits.is_empty()).then(|| digits.parse().unwrap_or(u32::MAX));
        // Variables are not supported, so each one becomes its default value or an empty string.
        let is_variable = digits.is_empty()
            && !self.take_while(|c| c.is_ascii_alphanumeric() || c == '_').is_empty();
        if number.is_none() && !is_variable {
            self.push('$');
            if has_bracket {
                self.push('{');
            }
            return;
        }
        let stop = self.stops.len();
        let start = self.length;
        self.stops.extend(number.map(|number| (number, start..start)));
        if has_bracket {
            match self.next() {
                Some(':') => self.read(depth + 1),
                Some('|') => self.read_choice(),
                Some('}') | None => {}
                Some(_) => self.skip_to_end(),
            }
        }
        if number.is_some() {
            self.stops[stop].1.end = self.length;
        }
    }

    /// Reads a choice up to `|}`, and inserts its first option.
    fn read_choice(&mut self) {
        let mut is_first = true;
        while let Some(c) = self.next() {
            let c = match c {
                '|' if self.eat('}') => return,
                ',' => {
                    is_first = false;
                    continue;
                }
                '\\' => self.escaped("$}\\,|").unwrap_or(c),
                c => c,
            };
            if is_first {
                self.push(c);
            }
        }
    }

    /// Skips a transform such as `/regex/format/`, up to the closing `}`.
    fn skip_to_end(&mut self) {
        let mut depth = 1;
        while depth > 0
            && let Some(c) = self.next()
        {
            match c {
                '\\' => {
                    self.next();
                }
                '{' => depth += 1,
                '}' => depth -= 1,
                _ => {}
            }
        }
    }

    fn next(&mut self) -> Option<char> {
        let c = self.rest.chars().next()?;
        self.rest = &self.rest[c.len_utf8()..];
        Some(c)
    }

    fn eat(&mut self, c: char) -> bool {
        let rest = self.rest.strip_prefix(c);
        self.rest = rest.unwrap_or(self.rest);
        rest.is_some()
    }

    /// Returns the next character if it is in `all`, the characters that a backslash can escape.
    fn escaped(&mut self, all: &str) -> Option<char> {
        if self.rest.starts_with(|c| all.contains(c)) { self.next() } else { None }
    }

    fn take_while(&mut self, fits: impl Fn(char) -> bool) -> &'a str {
        let end = self.rest.find(|c| !fits(c)).unwrap_or(self.rest.len());
        let (taken, rest) = self.rest.split_at(end);
        self.rest = rest;
        taken
    }

    fn push(&mut self, c: char) {
        self.text.push(c);
        self.length += 1;
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[expect(clippy::single_range_in_vec_init, reason = "one place is a list with one range")]
    #[test]
    fn places_have_their_order_and_the_last_one_is_where_the_cursor_ends() {
        let cases: [(&str, &str, &[Range<usize>]); 14] = [
            ("add(${1:one}, ${2:two})$0", "add(one, two)", &[4..7, 9..12, 13..13]),
            ("$2 $1", " ", &[1..1, 0..0, 1..1]),
            ("if $0 {}", "if  {}", &[3..3]),
            ("é${1:ü}", "éü", &[1..2, 2..2]),
            ("${1:a(${2:b})}", "a(b)", &[0..4, 2..3, 4..4]),
            ("${1:x} $1", "x ", &[0..1, 2..2, 2..2]),
            (r"\$1 \\ \} \n ${1:\}}", r"$1 \ } \n }", &[10..11, 11..11]),
            (r"${1|a\,b,c|}!", "a,b!", &[0..3, 4..4]),
            ("$NAME-${NAME}-${NAME:x$1}", "--x", &[3..3, 3..3]),
            ("${1/(a{2})/${1:b}/g}c", "c", &[0..0, 1..1]),
            ("$ ${ ${} $", "$ ${ ${} $", &[10..10]),
            ("a}b", "a}b", &[3..3]),
            ("${1:ab", "ab", &[0..2, 2..2]),
            ("${99999999999:a}$1", "a", &[1..1, 0..1, 1..1]),
        ];
        for (source, text, stops) in cases {
            let expected = Snippet { text: text.into(), stops: stops.into() };
            assert_eq!(parse(source), expected, "{source}");
        }
    }

    #[test]
    fn a_very_deep_text_is_read() {
        let snippet = parse(&"${1:".repeat(100_000));
        assert!(snippet.text.starts_with("${1:"));
    }

    proptest! {
        #[test]
        fn places_are_always_in_the_text(source in r"([${}:|,/\\019aé\n]|\$\{|\$\{1[:|/]){0,40}") {
            let Snippet { text, stops } = parse(&source);
            let length = text.chars().count();
            prop_assert!(!stops.is_empty());
            for stop in stops {
                prop_assert!(stop.start <= stop.end && stop.end <= length);
            }
        }
    }
}
