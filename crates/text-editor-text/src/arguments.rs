//! The call around a position, by the brackets of the code. The window needs it after each key, and
//! only the host has a grammar.

use crate::{Place, Syntax, Text};

/// Number of characters before a position that are searched for the start of a call.
const REACH: usize = 5_000;

/// The arguments of a call around a position.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Arguments {
    /// The position of the opening parenthesis.
    pub start: usize,
    /// The number of commas from the opening parenthesis to the position, without those in inner
    /// brackets.
    pub commas: usize,
}

/// Returns the innermost call whose arguments contain a position. A block inside the arguments does
/// not belong to the call.
pub fn arguments(
    text: &Text,
    syntax: impl Fn(Place) -> Syntax,
    position: usize,
) -> Option<Arguments> {
    let (mut depth, mut commas) = (0_usize, 0);
    let mut start = position;
    let mut before = text.characters_before(position).take(REACH).peekable();
    while let Some(character) = before.next() {
        start -= 1;
        let counts = matches!(character, '(' | ')' | '[' | ']' | '{' | '}' | ',');
        if !counts || syntax(text.place(start)) != Syntax::Code {
            continue;
        }
        let is_called =
            |last: &char| last.is_alphanumeric() || matches!(last, '_' | '>' | ')' | ']');
        match character {
            ')' | ']' | '}' => depth += 1,
            '(' | '[' | '{' if depth > 0 => depth -= 1,
            _ if depth > 0 => {}
            ',' => commas += 1,
            '(' if before.peek().is_some_and(is_called) => {
                return Some(Arguments { start, commas });
            }
            '{' => return None,
            // A tuple or a list is one argument of the call around it.
            _ => commas = 0,
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Returns the start of the call and its commas at the `|` in a line. Quotes mark a string.
    fn at(marked: &str) -> Option<(usize, usize)> {
        let position = marked.chars().position(|character| character == '|').unwrap();
        let line = marked.replacen('|', "", 1);
        let syntax = |place: Place| {
            let quotes = line.chars().take(place.column).filter(|character| *character == '"');
            if quotes.count() % 2 == 1 { Syntax::Literal } else { Syntax::Code }
        };
        let found = arguments(&Text::from(line.as_str()), syntax, position)?;
        Some((found.start, found.commas))
    }

    #[test]
    fn the_innermost_call_counts_its_own_commas() {
        assert_eq!(at("f(|)"), Some((1, 0)));
        assert_eq!(at("f(a, |b)"), Some((1, 1)));
        assert_eq!(at("f(a, g(b, c|))"), Some((6, 1)));
        assert_eq!(at("f(a, g(b, c), |)"), Some((1, 2)));
        assert_eq!(at("a::<B>(|"), Some((6, 0)));
        assert_eq!(at("f()(1, |"), Some((3, 1)));
    }

    #[test]
    fn a_tuple_or_a_list_is_one_argument() {
        assert_eq!(at("f(a, (b, c|))"), Some((1, 1)));
        assert_eq!(at("f([1, 2, 3|])"), Some((1, 0)));
        assert_eq!(at("(a, |b)"), None);
    }

    #[test]
    fn strings_and_blocks_are_not_part_of_the_call() {
        assert_eq!(at("f(\"(, \", |)"), Some((1, 1)));
        assert_eq!(at("f(\"a, |\")"), Some((1, 0)));
        assert_eq!(at("f({ a; |})"), None);
        assert_eq!(at("f(a) |"), None);
        assert_eq!(at("|f(a)"), None);
    }
}
