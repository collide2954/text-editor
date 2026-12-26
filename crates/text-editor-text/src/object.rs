//! Parts of the text around a position, such as a word, a paragraph or the content of brackets.

use std::fmt;
use std::ops::Range;
use std::str::FromStr;

use crate::movement::{Class, Step, Walk, partner};
use crate::{Area, Extent, Reach, Size, Text};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Object {
    Word(Size),
    Paragraph,
    Quote(char),
    /// The pair of brackets with this opening bracket.
    Bracket(char),
    /// The pair of tags in XML or HTML.
    Tag,
}

const NAMES: &[(&str, Object)] = &[
    ("word", Object::Word(Size::Short)),
    ("long-word", Object::Word(Size::Long)),
    ("paragraph", Object::Paragraph),
    ("\"", Object::Quote('"')),
    ("'", Object::Quote('\'')),
    ("`", Object::Quote('`')),
    ("(", Object::Bracket('(')),
    ("[", Object::Bracket('[')),
    ("{", Object::Bracket('{')),
    ("<", Object::Bracket('<')),
    ("tag", Object::Tag),
];

impl FromStr for Object {
    type Err = ();

    fn from_str(name: &str) -> Result<Self, ()> {
        NAMES.iter().find(|(own, _)| *own == name).map(|(_, object)| *object).ok_or(())
    }
}

impl fmt::Display for Object {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = NAMES.iter().find(|(_, object)| object == self);
        f.write_str(name.map_or("", |(name, _)| name))
    }
}

impl Object {
    /// Whether the object can contain another one of its kind.
    pub const fn is_nested(self) -> bool {
        matches!(self, Self::Bracket(_) | Self::Tag)
    }

    /// Returns the object at a position. With `is_around`, it includes the space beside it or its
    /// brackets. The count is the number of objects in a row, or of the level outside.
    pub fn at(self, text: &Text, at: usize, times: usize, is_around: bool) -> Option<Area> {
        match self {
            Self::Word(size) => word(text, at, size, times, is_around).map(Area::Characters),
            Self::Paragraph => paragraph(text, at, times, is_around),
            Self::Quote(quote) => quoted(text, at, quote, times, is_around).map(Area::Characters),
            Self::Bracket(open) => {
                let pair = brackets(text, at, open, times)?;
                Some(content(text, pair.start..pair.start + 1, pair.end - 1..pair.end, is_around))
            }
            Self::Tag => {
                let (open, close) = tags(text, at, times)?;
                Some(content(text, open, close, is_around))
            }
        }
    }

    /// Returns the object that makes a selection larger. This is the one around it, or the selection
    /// together with the next one. Paragraphs end at the first character of the last line.
    pub fn beyond(
        self,
        text: &Text,
        own: &Range<usize>,
        is_backward: bool,
        (times, is_around): (usize, bool),
    ) -> Option<Area> {
        if self.is_nested() {
            // The pair that starts the selection is no new one.
            let starts = |open| text.characters_after(own.start).next() == Some(open);
            let is_own = matches!(self, Self::Bracket(open) if starts(open));
            let mut level = times + usize::from(is_own);
            loop {
                let area = self.at(text, own.start, level, is_around)?;
                let range = area.range(text);
                if range.start < own.start || range.end > own.end {
                    return Some(area);
                }
                level += 1;
            }
        }
        if self == Self::Paragraph {
            let (first, last) = Area::Characters(own.clone()).first_and_last_line(text);
            if first == last {
                return self.at(text, own.start, times, is_around);
            }
            let line = if is_backward { first.checked_sub(1)? } else { last + 1 };
            (line <= text.last_line()).then_some(())?;
            let next = self.at(text, text.line_start(line), times, is_around)?;
            let (above, below) = next.first_and_last_line(text);
            return Some(Area::Characters(if is_backward {
                text.line_start(above)..own.end
            } else {
                own.start..text.next_character(text.line_start(below))
            }));
        }
        let (first, last) = Area::Characters(own.clone()).first_and_last_line(text);
        let is_quote = matches!(self, Self::Quote(_));
        if let (Self::Word(size), true) = (self, is_backward) {
            let start = word_before(text, own.start, size, times, is_around)?;
            return Some(Area::Characters(start..own.end));
        }
        let is_at_end = own.end >= text.line_end(text.last_line());
        if is_at_end || is_quote && (first != last || is_backward) {
            return None;
        }
        let next = self.at(text, own.end, times, is_around)?;
        let range = next.range(text);
        Some(Area::Characters(range.start.min(own.start)..range.end.max(own.end)))
    }
}

fn word(text: &Text, at: usize, size: Size, times: usize, is_around: bool) -> Option<Range<usize>> {
    let mut walk = Walk::new(text, at);
    let class = walk.class(size);
    while !walk.is_line_start() {
        walk.back();
        if walk.class(size) != class {
            walk.forward();
            break;
        }
    }
    let start = walk.position();
    // Skips the characters of one class in the line.
    let skip = |walk: &mut Walk<'_>| {
        let class = walk.class(size);
        while walk.character().is_some() && walk.class(size) == class {
            walk.forward();
        }
    };
    let mut has_space = false;
    for turn in 0..times {
        if turn > 0 && walk.character().is_none() && walk.forward() == Step::Stopped {
            return None;
        }
        has_space = walk.class(size) == Class::Space;
        skip(&mut walk);
        if is_around && has_space {
            // The space before a word can go over several lines. An empty line is a word too.
            while walk.character().is_none() {
                if walk.forward() == Step::Stopped {
                    return None;
                }
                if walk.is_empty_line() {
                    break;
                }
                if walk.class(size) == Class::Space {
                    skip(&mut walk);
                }
            }
            skip(&mut walk);
        } else if is_around && walk.character().is_some() && walk.class(size) == Class::Space {
            has_space = true;
            skip(&mut walk);
        }
    }
    let end = walk.position();
    if !is_around || has_space {
        return Some(start..end);
    }
    let line = text.line_start(text.place(start).line);
    let before = text.slice(line..start);
    let spaces = before.chars().rev().take_while(|own| matches!(own, ' ' | '\t')).count();
    Some(if start - spaces > line { start - spaces } else { start }..end)
}

/// Returns the start of a word before a position, with the space on its other side.
fn word_before(text: &Text, at: usize, size: Size, times: usize, is_around: bool) -> Option<usize> {
    let mut walk = Walk::new(text, at);
    for _ in 0..times {
        if walk.back() == Step::LineAbove && !walk.is_line_start() {
            walk.back();
        }
        let is_space = walk.class(size) == Class::Space;
        if is_around == is_space {
            walk.words_before(size, 1).then_some(())?;
        } else {
            walk.word_ends_before(size, 1).then_some(())?;
            if walk.forward() == Step::AtEnd && !walk.is_line_start() {
                walk.forward();
            }
        }
    }
    Some(walk.position())
}

fn paragraph(text: &Text, at: usize, times: usize, is_around: bool) -> Option<Area> {
    let last = text.last_line();
    let is_blank = |line: usize| text.is_blank(line);
    let mut first = text.place(at).line.min(last);
    let starts_blank = is_blank(first);
    while first > 0 && is_blank(first - 1) == starts_blank {
        first -= 1;
    }
    let skip = |mut line: usize, blank: bool| {
        while line <= last && is_blank(line) == blank {
            line += 1;
        }
        line
    };
    let mut end = first;
    for _ in 0..times {
        if end > last {
            return None;
        }
        let own = is_blank(end);
        end = skip(end, own);
        if is_around {
            if own && end > last {
                return None;
            }
            end = skip(end, !own);
        }
    }
    if is_around && !starts_blank && !is_blank(end - 1) {
        while first > 0 && is_blank(first - 1) {
            first -= 1;
        }
    }
    Some(Area::lines(text, first, end - 1))
}

fn quoted(
    text: &Text,
    at: usize,
    quote: char,
    times: usize,
    is_around: bool,
) -> Option<Range<usize>> {
    let line = text.place(at).line;
    let start = text.line_start(line);
    let line: Vec<char> = text.slice(start..text.line_end(line)).chars().collect();
    let column = at - start;
    let escapes = |at: usize| line[..at].iter().rev().take_while(|own| **own == '\\').count();
    let next = |from: usize, is_end: bool| {
        (from..line.len()).find(|&at| line[at] == quote && !(is_end && escapes(at) % 2 == 1))
    };
    let (open, close) = if line.get(column) == Some(&quote) {
        let mut open = next(0, false)?;
        loop {
            let close = next(open + 1, true)?;
            if open <= column && column <= close {
                break (open, close);
            }
            open = next(close + 1, false).filter(|open| *open <= column)?;
        }
    } else {
        let before = (0..column).rev().find(|&at| line[at] == quote && escapes(at) % 2 == 0);
        let open = before.or_else(|| next(column, false))?;
        (open, next(open + 1, true)?)
    };
    let is_space = |at: usize| matches!(line.get(at), Some(' ' | '\t'));
    let (mut first, mut last) = (open, close + 1);
    if is_around {
        if is_space(last) {
            last += (last..line.len()).take_while(|at| is_space(*at)).count();
        } else {
            first -= (0..first).rev().take_while(|at| is_space(*at)).count();
        }
    } else if times < 2 {
        (first, last) = (open + 1, close);
    }
    Some(start + first..start + last)
}

/// Returns the range of the brackets around a position, or of those at it or after it.
fn brackets(text: &Text, at: usize, open: char, times: usize) -> Option<Range<usize>> {
    let close = match open {
        '(' => ')',
        '[' => ']',
        '{' => '}',
        _ => '>',
    };
    let is_open = text.characters_after(at).next() == Some(open);
    let depth = times - usize::from(is_open);
    let start = if depth == 0 { Some(at) } else { partner(text, at, (close, open), depth) };
    // Without brackets around the position, the next ones count.
    let next = || text.characters_after(at).position(|own| own == open).map(|after| at + after);
    let start = start.or_else(|| if times == 1 { next() } else { None })?;
    let end = partner(text, start, (open, close), 1)?;
    Some(start..end + 1)
}

/// Returns the area between two brackets or tags. The lines of a block do not include the line
/// break after the first bracket and the indentation of the second one.
fn content(text: &Text, open: Range<usize>, close: Range<usize>, is_around: bool) -> Area {
    if is_around {
        return Area::Characters(open.start..close.end);
    }
    let line = text.place(close.start).line;
    let is_at_line_start =
        close.start <= text.first_letter(line) && text.line_start(line) > open.end;
    if !is_at_line_start {
        return Area::Characters(open.end..close.start);
    }
    let is_at_line_end = open.end == text.line_end(text.place(open.end).line);
    let start = if is_at_line_end { open.end + 1 } else { open.end };
    Area::between(text, start, Reach { head: text.line_start(line), extent: Extent::Before })
}

/// Returns the ranges of the opening and of the closing tag around a position.
fn tags(text: &Text, at: usize, times: usize) -> Option<(Range<usize>, Range<usize>)> {
    let characters: Vec<char> = text.to_string().chars().collect();
    let mut open: Vec<(String, Range<usize>)> = Vec::new();
    let mut found = Vec::new();
    let mut place = 0;
    while let Some(start) = (place..characters.len()).find(|&at| characters[at] == '<') {
        let Some(end) = (start..characters.len()).find(|&at| characters[at] == '>') else { break };
        place = end + 1;
        let is_close = characters.get(start + 1) == Some(&'/');
        let name = &characters[start + 1 + usize::from(is_close)..end];
        let name: String =
            name.iter().take_while(|own| !own.is_whitespace() && **own != '/').collect();
        let is_name = name.starts_with(|own: char| own.is_alphabetic() || own == '_');
        if !is_name || characters[end - 1] == '/' {
            continue;
        }
        if !is_close {
            open.push((name, start..place));
        } else if let Some(index) = open.iter().rposition(|(own, _)| *own == name) {
            let (_, first) = open.swap_remove(index);
            open.truncate(index);
            if first.start <= at && at < place {
                found.push((first, start..place));
            }
        }
    }
    // An inner pair closes before the outer one.
    found.into_iter().nth(times - 1)
}
