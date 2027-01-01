//! Movements by the structure of the text, such as words, paragraphs and pairs of brackets. The last
//! line of a document that ends with a line break is the one before the break.

use std::fmt;
use std::ops::Range;
use std::str::FromStr;

use unicode_segmentation::UnicodeSegmentation;

use crate::Text;

/// The characters that make up a word.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Size {
    /// Either letters, digits and `_`, or other characters.
    Short,
    /// All characters between two spaces.
    Long,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Movement {
    Left,
    Right,
    LineStart,
    /// The first character of the line that is not whitespace.
    LineText,
    LineEnd,
    /// The last character of the line that is not whitespace.
    LineTextEnd,
    /// The column with the number of the count.
    Column,
    /// The first letter of a line above or below, or of this line with a count of 1.
    LineAbove,
    LineBelow,
    LineHere,
    Word(Size),
    WordEnd(Size),
    WordBefore(Size),
    WordEndBefore(Size),
    /// The end of the word at the cursor, or the next word from a space.
    WordRest(Size),
    Paragraph,
    ParagraphBefore,
    /// The other bracket of the pair at the cursor or after it in the line. With a count, this is
    /// the line after this part of the text in percent.
    Pair,
    /// The bracket around the cursor that opens or closes the pair. The count is the number of
    /// levels, up to the outermost pair.
    Around(char),
    /// The first or the last line of the text, or the line with the number of the count.
    TextStart,
    TextEnd,
    Find(Find),
}

/// The search for a character in the line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Find {
    pub character: char,
    pub is_forward: bool,
    /// Whether the cursor stops one character before the found one.
    pub is_before: bool,
    /// Whether the search repeats an earlier one, which does not find the same character again.
    pub is_again: bool,
}

/// The use of a movement. It decides how far the movement goes at the end of a line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Use {
    /// The cursor stays on a character.
    Cursor,
    /// The end of a selection, which can include a line break.
    Selection,
    /// The range between the cursor and the target.
    Target,
}

/// The part of the text between the cursor and a target.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Extent {
    /// The characters before the later position.
    Before,
    /// The characters up to the later position, with the one at it.
    Through,
    Lines,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reach {
    pub head: usize,
    pub extent: Extent,
}

const NAMES: &[(&str, Movement)] = &[
    ("left", Movement::Left),
    ("right", Movement::Right),
    ("line-start", Movement::LineStart),
    ("line-text", Movement::LineText),
    ("line-end", Movement::LineEnd),
    ("line-text-end", Movement::LineTextEnd),
    ("column", Movement::Column),
    ("line-above", Movement::LineAbove),
    ("line-below", Movement::LineBelow),
    ("line-here", Movement::LineHere),
    ("word", Movement::Word(Size::Short)),
    ("long-word", Movement::Word(Size::Long)),
    ("word-end", Movement::WordEnd(Size::Short)),
    ("long-word-end", Movement::WordEnd(Size::Long)),
    ("word-before", Movement::WordBefore(Size::Short)),
    ("long-word-before", Movement::WordBefore(Size::Long)),
    ("word-end-before", Movement::WordEndBefore(Size::Short)),
    ("long-word-end-before", Movement::WordEndBefore(Size::Long)),
    ("word-rest", Movement::WordRest(Size::Short)),
    ("long-word-rest", Movement::WordRest(Size::Long)),
    ("paragraph", Movement::Paragraph),
    ("paragraph-before", Movement::ParagraphBefore),
    ("pair", Movement::Pair),
    ("opening-(", Movement::Around('(')),
    ("closing-)", Movement::Around(')')),
    ("opening-{", Movement::Around('{')),
    ("closing-}", Movement::Around('}')),
    ("text-start", Movement::TextStart),
    ("text-end", Movement::TextEnd),
];

impl FromStr for Movement {
    type Err = ();

    fn from_str(name: &str) -> Result<Self, ()> {
        NAMES.iter().find(|(own, _)| *own == name).map(|(_, movement)| *movement).ok_or(())
    }
}

impl fmt::Display for Movement {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = NAMES.iter().find(|(_, movement)| movement == self);
        f.write_str(name.map_or("find", |(name, _)| name))
    }
}

impl Movement {
    /// Whether the movement can go far, so that a command can return to the position before it.
    pub const fn is_jump(self) -> bool {
        matches!(
            self,
            Self::Paragraph
                | Self::ParagraphBefore
                | Self::Pair
                | Self::Around(_)
                | Self::TextStart
                | Self::TextEnd
        )
    }

    /// Returns the target of the movement from a position, or `None` if there is none.
    pub fn go(self, text: &Text, from: usize, count: Option<usize>, used: Use) -> Option<Reach> {
        let times = count.unwrap_or(1).max(1);
        let is_target = used == Use::Target;
        let walk = Walk::new(text, from);
        let line = walk.line;
        let before = |head| Some(Reach { head, extent: Extent::Before });
        let through = |head| Some(Reach { head, extent: Extent::Through });
        // An accent can belong to the last space of an indentation.
        let letter = |line| text.character_start(text.first_letter(line));
        let lines = |line| Some(Reach { head: letter(line), extent: Extent::Lines });
        match self {
            Self::Left => {
                let moved = walk.at.saturating_sub(times);
                (is_target || moved < walk.at).then_some(())?;
                before(walk.position_of(moved))
            }
            Self::Right => {
                let end = walk.stops.len();
                let last = if used == Use::Cursor { end.saturating_sub(1) } else { end };
                let moved = walk.at.saturating_add(times).min(last);
                (is_target || moved > walk.at).then_some(())?;
                before(walk.position_of(moved))
            }
            Self::LineStart => before(text.line_start(line)),
            Self::LineText => {
                let used = if is_target { Use::Cursor } else { used };
                before(letter(line).min(text.last_place(line, used)))
            }
            Self::LineEnd => {
                let below = line.saturating_add(times - 1);
                (below == line || line < text.last_line()).then_some(())?;
                through(text.last_place(below.min(text.last_line()), used))
            }
            Self::LineTextEnd => {
                (times == 1 || line < text.last_line()).then_some(())?;
                let below = line.saturating_add(times - 1).min(text.last_line());
                let content = text.line(below).unwrap_or_default();
                let start = text.line_start(below);
                let end = start + content.trim_end().chars().count();
                through(if end > start { text.previous_character(end) } else { start })
            }
            Self::Column => {
                let last = walk.stops.len().saturating_sub(1);
                before(walk.position_of(last.min(times - 1)))
            }
            Self::LineAbove => {
                (line > 0).then_some(())?;
                lines(line.saturating_sub(times))
            }
            Self::LineBelow => {
                (line < text.last_line()).then_some(())?;
                lines(line.saturating_add(times).min(text.last_line()))
            }
            Self::LineHere => {
                (times == 1 || line < text.last_line()).then_some(())?;
                lines(line.saturating_add(times - 1).min(text.last_line()))
            }
            Self::Word(_)
            | Self::WordRest(_)
            | Self::WordEnd(_)
            | Self::WordBefore(_)
            | Self::WordEndBefore(_) => self.by_words(walk, times, used),
            Self::Paragraph => {
                let (below, is_end) = paragraph(text, line, true, times)?;
                match text.line_end(below) {
                    end if is_end && end > text.line_start(below) => {
                        through(text.previous_character(end))
                    }
                    _ => before(text.line_start(below)),
                }
            }
            Self::ParagraphBefore => {
                before(text.line_start(paragraph(text, line, false, times)?.0))
            }
            Self::Pair => match count {
                Some(count) => {
                    (count <= 100).then_some(())?;
                    lines((count * (text.last_line() + 1)).div_ceil(100).max(1) - 1)
                }
                None => through(pair(text, from)?),
            },
            Self::Around(bracket) => before(around(text, from, bracket, times)?),
            Self::TextStart => lines(times.min(text.last_line() + 1) - 1),
            Self::TextEnd => lines(
                count.map_or(text.last_line(), |count| count.clamp(1, text.last_line() + 1) - 1),
            ),
            Self::Find(find) => {
                let head = find.go(&walk, times)?;
                if find.is_forward { through(head) } else { before(head) }
            }
        }
    }

    /// Returns the target of a movement by words.
    fn by_words(self, mut walk: Walk<'_>, times: usize, used: Use) -> Option<Reach> {
        let (text, from) = (walk.text, walk.position());
        let is_target = used == Use::Target;
        let before = |head| Some(Reach { head, extent: Extent::Before });
        let through = |head| Some(Reach { head, extent: Extent::Through });
        match self {
            Self::Word(size) => {
                let is_whole = walk.words(size, times, is_target);
                (is_whole || is_target || walk.position() > from).then_some(())?;
                let head = walk.position();
                let is_moved = head > from && used != Use::Target;
                let last = text.last_place(walk.line, used);
                (!is_moved || head <= last || last > from).then_some(())?;
                before(if is_moved { head.min(last) } else { head })
            }
            Self::WordRest(size) if walk.class(size) != Class::Space => {
                let is_whole = walk.word_ends(size, times, true);
                walk.settle();
                (is_whole || is_target || walk.position() > from).then_some(())?;
                through(walk.position())
            }
            Self::WordRest(size) => Self::Word(size).by_words(walk, times, used),
            Self::WordEnd(size) => {
                let is_whole = walk.word_ends(size, times, false);
                walk.settle();
                (is_whole || is_target || walk.position() > from).then_some(())?;
                through(walk.position())
            }
            Self::WordBefore(size) => {
                walk.words_before(size, times).then_some(())?;
                before(walk.position())
            }
            Self::WordEndBefore(size) => {
                let is_whole = walk.word_ends_before(size, times);
                (is_whole || !is_target && walk.position() < from).then_some(())?;
                through(walk.position())
            }
            _ => None,
        }
    }
}

impl Find {
    fn go(self, walk: &Walk<'_>, times: usize) -> Option<usize> {
        let is_found = |(_, stop): &(usize, &(usize, char))| stop.1 == self.character;
        let stops = walk.stops.iter().enumerate();
        let near = usize::from(self.is_before && self.is_again);
        let (found, back) = if self.is_forward {
            let mut found = stops.skip(walk.at + 1 + near).filter(is_found);
            (found.nth(times - 1)?.0, -1)
        } else {
            let mut found = stops.take(walk.at.saturating_sub(near)).rev().filter(is_found);
            (found.nth(times - 1)?.0, 1)
        };
        let back = if self.is_before { back } else { 0 };
        Some(walk.position_of(found.saturating_add_signed(back)))
    }
}

impl Text {
    /// Returns the last line, without the empty one after a line break at the end.
    pub fn last_line(&self) -> usize {
        let last = self.line_count() - 1;
        if last > 0 && self.line_start(last) == self.len() { last - 1 } else { last }
    }

    /// Returns the last position in a line that a movement can reach. This is the last character, or
    /// the end of the line for a selection or a target.
    pub fn last_place(&self, line: usize, used: Use) -> usize {
        let end = self.line_end(line);
        if used == Use::Cursor && end > self.line_start(line) {
            self.previous_character(end)
        } else {
            end
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Class {
    /// A space, a tab or the end of a line.
    Space,
    Other,
    /// A part of a word, which ends before another script as in Vim.
    Word(Script),
}

/// The writing system of a character in a word. Chinese and Japanese are written without spaces
/// between words.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Script {
    /// All scripts with spaces between their words, and the digits.
    Spaced,
    Chinese,
    Hiragana,
    Katakana,
    Korean,
}

impl Script {
    /// Returns the script of a character, or `None` if words do not contain it.
    pub fn of(character: char) -> Option<Self> {
        is_in_word(character).then_some(match character {
            '\u{3040}'..='\u{309f}' => Self::Hiragana,
            '\u{30a0}'..='\u{30ff}' => Self::Katakana,
            '\u{ac00}'..='\u{d7a3}' => Self::Korean,
            '\u{3005}'..='\u{3007}'
            | '\u{3300}'..='\u{9fff}'
            | '\u{f900}'..='\u{faff}'
            | '\u{20000}'..='\u{3ffff}' => Self::Chinese,
            _ => Self::Spaced,
        })
    }

    /// Whether a word of Emacs continues from this script to the next one. In Japanese, the ending of a
    /// word follows its Chinese characters.
    pub fn continues(self, next: Self) -> bool {
        self == next || self == Self::Chinese && matches!(next, Self::Hiragana | Self::Katakana)
    }
}

/// Returns the word at a position or the next one in its line, or else the next other characters.
pub fn word_at(text: &Text, position: usize) -> Option<Range<usize>> {
    let place = text.place(position);
    let line: Vec<char> = text.line(place.line)?.chars().collect();
    let find = |is_part: fn(&char) -> bool| {
        let first = place.column + line.get(place.column..)?.iter().position(is_part)?;
        let script = Script::of(line[first]);
        let is_part = |own: &&char| is_part(own) && Script::of(**own) == script;
        let before = line[..first].iter().rev().take_while(is_part).count();
        let after = line[first..].iter().take_while(is_part).count();
        let start = text.line_start(place.line) + first;
        Some(start - before..start + after)
    };
    find(|own| is_in_word(*own)).or_else(|| find(|own| !own.is_whitespace() && !is_in_word(*own)))
}

/// Whether words contain a character.
pub fn is_in_word(character: char) -> bool {
    character.is_alphanumeric() || character == '_'
}

/// Whether the words with this character have spaces between them, unlike those of Chinese or Japanese.
pub fn has_spaces(character: char) -> bool {
    Script::of(character) == Some(Script::Spaced)
}

/// The result of one step of a [`Walk`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    Inside,
    /// The step went to the end of the line, or from there to the next line.
    AtEnd,
    /// The step went to the end of the line above.
    LineAbove,
    /// The text ends here, and the position did not change.
    Stopped,
}

/// A position that moves by grapheme clusters. The end of each line is a position of its own.
pub(crate) struct Walk<'a> {
    text: &'a Text,
    pub line: usize,
    /// The column and the first character of each cluster of the line.
    stops: Vec<(usize, char)>,
    /// The index of the cluster, or the number of clusters at the end of the line.
    at: usize,
}

impl<'a> Walk<'a> {
    pub fn new(text: &'a Text, position: usize) -> Self {
        let place = text.place(position);
        let mut walk = Self { text, line: 0, stops: Vec::new(), at: 0 };
        walk.enter(place.line);
        walk.at = walk.stops.partition_point(|(column, _)| *column < place.column);
        walk
    }

    fn enter(&mut self, line: usize) {
        let content = self.text.line(line).unwrap_or_default();
        let mut column = 0;
        self.line = line;
        self.stops = content
            .graphemes(true)
            .map(|cluster| {
                let start = column;
                column += cluster.chars().count();
                (start, cluster.chars().next().unwrap_or(' '))
            })
            .collect();
    }

    fn position_of(&self, at: usize) -> usize {
        let stop = self.stops.get(at);
        let line = self.text.line_start(self.line);
        stop.map_or_else(|| self.text.line_end(self.line), |(column, _)| line + column)
    }

    pub fn position(&self) -> usize {
        self.position_of(self.at)
    }

    /// Returns the character at the position, or `None` at the end of the line.
    pub fn character(&self) -> Option<char> {
        self.stops.get(self.at).map(|(_, character)| *character)
    }

    pub const fn is_line_start(&self) -> bool {
        self.at == 0
    }

    pub const fn is_empty_line(&self) -> bool {
        self.stops.is_empty()
    }

    pub fn class(&self, size: Size) -> Class {
        match self.character() {
            None | Some(' ' | '\t' | '\u{a0}') => Class::Space,
            Some(_) if size == Size::Long => Class::Other,
            Some(own) => Script::of(own).map_or(Class::Other, Class::Word),
        }
    }

    pub fn forward(&mut self) -> Step {
        if self.at < self.stops.len() {
            self.at += 1;
            return if self.at == self.stops.len() { Step::AtEnd } else { Step::Inside };
        }
        if self.line >= self.text.last_line() {
            return Step::Stopped;
        }
        self.enter(self.line + 1);
        self.at = 0;
        Step::AtEnd
    }

    pub fn back(&mut self) -> Step {
        if self.at > 0 {
            self.at -= 1;
            return Step::Inside;
        }
        if self.line == 0 {
            return Step::Stopped;
        }
        self.enter(self.line - 1);
        self.at = self.stops.len();
        Step::LineAbove
    }

    /// Moves from the end of a line to its last character.
    fn settle(&mut self) {
        if self.at == self.stops.len() {
            self.at = self.at.saturating_sub(1);
        }
    }

    /// Moves to the end of the characters of one class. Returns `false` at the end of the text.
    pub fn skip(&mut self, size: Size, class: Class, is_forward: bool) -> bool {
        while self.class(size) == class {
            let step = if is_forward { self.forward() } else { self.back() };
            if step == Step::Stopped {
                return false;
            }
        }
        true
    }

    /// Moves to the start of a later word. An empty line counts as a word. A target ends with the
    /// line of its last word. Returns whether the text has enough words.
    pub fn words(&mut self, size: Size, times: usize, is_target: bool) -> bool {
        for left in (0..times).rev() {
            let class = self.class(size);
            let is_last_line = self.line >= self.text.last_line();
            let ends = |step| step == Step::AtEnd && is_target && left == 0;
            match self.forward() {
                Step::Stopped => return false,
                Step::AtEnd if is_last_line => return false,
                step if ends(step) => return true,
                _ => {}
            }
            if class != Class::Space {
                while self.class(size) == class {
                    let step = self.forward();
                    if step == Step::Stopped || ends(step) {
                        return true;
                    }
                }
            }
            while self.class(size) == Class::Space && !self.is_empty_line() {
                let is_last_line = self.line >= self.text.last_line();
                match self.forward() {
                    Step::Stopped => return true,
                    Step::AtEnd if is_last_line => return true,
                    _ => {}
                }
            }
        }
        true
    }

    /// Moves to the end of a later word. With `stays`, the end of the word at the position counts,
    /// also from the end itself. Returns whether the text has enough words.
    pub fn word_ends(&mut self, size: Size, times: usize, stays: bool) -> bool {
        for turn in 0..times {
            let class = self.class(size);
            if self.forward() == Step::Stopped {
                return false;
            }
            if self.class(size) == class && class != Class::Space {
                if !self.skip(size, class, true) {
                    return false;
                }
            } else if turn > 0 || !stays || class == Class::Space {
                if !self.skip(size, Class::Space, true) {
                    return false;
                }
                if !self.skip(size, self.class(size), true) {
                    return false;
                }
            }
            self.back();
        }
        true
    }

    pub fn words_before(&mut self, size: Size, times: usize) -> bool {
        'words: for _ in 0..times {
            if self.back() == Step::Stopped {
                return false;
            }
            while self.class(size) == Class::Space {
                if self.is_empty_line() {
                    continue 'words;
                }
                if self.back() == Step::Stopped {
                    return true;
                }
            }
            if !self.skip(size, self.class(size), false) {
                return true;
            }
            self.forward();
        }
        true
    }

    pub fn word_ends_before(&mut self, size: Size, times: usize) -> bool {
        for _ in 0..times {
            let class = self.class(size);
            if self.back() == Step::Stopped {
                return false;
            }
            if class != Class::Space && !self.skip(size, class, false) {
                return true;
            }
            while self.class(size) == Class::Space && !self.is_empty_line() {
                if self.back() == Step::Stopped {
                    return true;
                }
            }
        }
        true
    }
}

/// Returns the empty line after or before a paragraph, and whether the text ended before that.
fn paragraph(text: &Text, line: usize, is_forward: bool, times: usize) -> Option<(usize, bool)> {
    let is_empty = |line| text.line_start(line) == text.line_end(line);
    let mut line = line;
    for left in (0..times).rev() {
        let mut has_text = !is_empty(line);
        loop {
            let next = if is_forward {
                Some(line + 1).filter(|next| *next <= text.last_line())
            } else {
                line.checked_sub(1)
            };
            let Some(next) = next else {
                return (left == 0).then_some((line, is_forward));
            };
            line = next;
            if is_empty(line) && has_text {
                break;
            }
            has_text |= !is_empty(line);
        }
    }
    Some((line, is_forward && line == text.last_line()))
}

const PAIRS: [(char, char); 3] = [('(', ')'), ('[', ']'), ('{', '}')];

fn opens(bracket: char) -> bool {
    PAIRS.iter().any(|(open, _)| *open == bracket)
}

fn other(bracket: char) -> Option<char> {
    PAIRS.iter().find_map(|&(open, close)| match bracket {
        _ if bracket == open => Some(close),
        _ if bracket == close => Some(open),
        _ => None,
    })
}

/// Returns the partner of the first bracket at a position or after it in the line.
fn pair(text: &Text, from: usize) -> Option<usize> {
    let rest = text.slice(from..text.line_end(text.place(from).line));
    let (at, bracket) = rest.chars().enumerate().find(|(_, own)| other(*own).is_some())?;
    partner(text, from + at, (bracket, other(bracket)?), 1)
}

/// Maximum number of characters between two brackets that [`brackets_at`] marks.
const NEAR: usize = 50_000;

/// Returns the positions of a bracket beside the cursor and of its partner. The bracket that faces
/// the cursor with its outer side has priority. `is_code` returns whether the bracket at a position
/// counts, because those in comments and strings do not.
pub fn brackets_at(
    text: &Text,
    cursor: usize,
    is_code: impl Fn(usize) -> bool,
) -> Option<[usize; 2]> {
    let at = |position: usize| {
        let own = text.characters_after(position).next()?;
        Some((position, own, other(own).filter(|_| is_code(position))?))
    };
    let after = at(cursor);
    let before = cursor.checked_sub(1).and_then(at);
    let outer_after = after.filter(|(_, own, _)| opens(*own));
    let outer_before = before.filter(|(_, own, _)| !opens(*own));
    let (from, own, wanted) = outer_after.or(outer_before).or(after).or(before)?;
    let mut depth = 1;
    let mut is_end = |(position, character): (usize, char)| {
        if (character == own || character == wanted) && is_code(position) {
            depth += if character == own { 1 } else { -1 };
        }
        (depth == 0).then_some(position)
    };
    let found = if opens(own) {
        let after = text.characters_after(from + 1).take(NEAR);
        (from + 1..).zip(after).find_map(&mut is_end)
    } else {
        let before = text.characters_before(from).take(NEAR);
        (0..from).rev().zip(before).find_map(&mut is_end)
    };
    Some([from, found?])
}

/// Returns the bracket around a position that is `times` levels outside.
fn around(text: &Text, from: usize, bracket: char, times: usize) -> Option<usize> {
    let own = other(bracket)?;
    let outside = |from: &usize| partner(text, *from, (own, bracket), 1);
    std::iter::successors(outside(&from), outside).take(times).last()
}

/// Returns the position of the bracket `wanted` that ends `depth` pairs, which start with `own`. The
/// search goes to the end of the text from an opening bracket, and to its start from a closing one.
pub(crate) fn partner(
    text: &Text,
    from: usize,
    (own, wanted): (char, char),
    depth: usize,
) -> Option<usize> {
    let mut depth = depth;
    let mut is_end = |character: char| {
        if character == own {
            depth += 1;
        } else if character == wanted {
            depth -= 1;
        }
        depth == 0
    };
    if opens(own) || own == '<' {
        let start = (from + 1).min(text.len());
        text.characters_after(start).position(&mut is_end).map(|at| start + at)
    } else {
        text.characters_before(from).position(&mut is_end).map(|at| from - at - 1)
    }
}
