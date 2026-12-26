//! Indentation by the brackets of the code. A grammar would know more, but only the host has one,
//! and typing cannot wait for the host.

use std::collections::BTreeMap;
use std::ops::Range;

use crate::tags::{Break, Level, Markup};
use crate::{Edit, Place, Tags, Text};

/// Number of lines at the start of a document that determine its indentation unit.
const SAMPLE: usize = 10_000;
/// Number of spaces that count as one tab when a line loses one unit.
const TAB: usize = 4;

/// The syntax of a character. Only brackets in `Code` count.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Syntax {
    Code,
    Comment,
    /// A string or a character literal.
    Literal,
    /// The name in a tag.
    Tag,
}

/// The syntax of the blocks in a language.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Blocks<'a> {
    /// The text is not code.
    None,
    Brackets,
    /// Indentation. Only the user can end such a block.
    After(Starts<'a>),
    /// Tags, and brackets in code.
    Tags(Tags),
}

/// The signs in a language where the indentation of the lines marks the blocks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Starts<'a> {
    /// The last character of a line before a block, such as `:` in Python. It also separates the name
    /// from the value in a list item.
    pub block: char,
    /// The last words of a line before an indented text, such as `|` in YAML.
    pub text: &'a [String],
    /// The sign of a list item, such as `-` in YAML.
    pub item: Option<char>,
}

impl Starts<'static> {
    pub const fn new(block: char) -> Self {
        Self { block, text: &[], item: None }
    }
}

impl Starts<'_> {
    /// Whether a line with this last word starts a block.
    fn opens(self, word: &str) -> bool {
        word.ends_with(self.block) || self.text.iter().any(|own| own == word)
    }

    /// Returns the length of the item signs before the first letter of a line, such as `- ` in
    /// `- name: x`.
    fn signs(self, letters: &str) -> usize {
        let mut rest = letters;
        while let Some(after) = self.item.and_then(|item| rest.strip_prefix(item))
            && after.starts_with(' ')
        {
            rest = after.trim_start_matches(' ');
        }
        letters.len() - rest.len()
    }
}

impl Blocks<'_> {
    /// Returns the tags of a document, if its language has some.
    pub(crate) fn markup<'a>(
        self,
        text: &'a Text,
        syntax: &impl Fn(Place) -> Syntax,
    ) -> Option<Markup<'a>> {
        let Self::Tags(tags) = self else { return None };
        Some(Markup::read(text, tags, syntax))
    }

    /// Returns the indentation of a line together with the signs of its list items. The lines of an
    /// item with a name or with an open bracket have this indentation, and the next item has the one of
    /// the line. Only the part before `end` counts.
    fn level(
        self,
        text: &Text,
        syntax: &impl Fn(Place) -> Syntax,
        line: usize,
        end: usize,
        has_bracket: bool,
    ) -> String {
        let own = indentation(text, line);
        let first = text.first_letter(line);
        let Self::After(starts) = self else { return own };
        if end <= first || syntax(text.place(first)) != Syntax::Code {
            return own;
        }
        let letters = text.slice(first..end);
        let signs = starts.signs(&letters);
        let mut next = letters.chars().skip(signs).enumerate().peekable();
        let mut is_name = false;
        while let Some((index, character)) = next.next() {
            let is_end = next.peek().is_none_or(|(_, next)| next.is_whitespace());
            is_name |= character == starts.block
                && is_end
                && syntax(text.place(first + signs + index)) == Syntax::Code;
        }
        if is_name || has_bracket { own + &" ".repeat(signs) } else { own }
    }
}

/// Returns the indentation unit that a document uses, or `None` if its lines do not show one. It is
/// a tab if most of the indented lines start with a tab. Otherwise it is the most frequent number
/// of spaces that a line has more than the line above.
pub fn indent_unit(text: &Text) -> Option<String> {
    let (mut tabs, mut spaces) = (0, 0);
    let mut steps = [(8, 0), (4, 0), (3, 0), (2, 0)];
    let mut above = 0;
    for line in (0..text.line_count().min(SAMPLE)).filter_map(|line| text.line(line)) {
        let indent = &line[..line.len() - line.trim_start().len()];
        if indent.len() == line.len() {
            continue;
        }
        tabs += usize::from(indent.starts_with('\t'));
        // A single space is the alignment of a block comment, and not an indentation.
        spaces += usize::from(indent.starts_with("  "));
        let width = indent.chars().take_while(|character| *character == ' ').count();
        for (step, count) in &mut steps {
            *count += usize::from(width == above + *step);
        }
        above = width;
    }
    if tabs > spaces {
        return Some("\t".into());
    }
    let (step, count) = steps.into_iter().max_by_key(|(_, count)| *count)?;
    (count > 0).then(|| " ".repeat(step))
}

/// Returns the edit that replaces a range with a line break. The new line starts with the
/// indentation of the line, and with one more unit after an opening bracket or another start of a
/// block. The matching closing bracket directly after the range moves to a line of its own. The edit
/// also removes the whitespace around the range. In code with brackets, an empty line counts with
/// the indentation from `indent`. The tags in `markup` count like brackets.
pub fn new_line(
    text: &Text,
    syntax: &impl Fn(Place) -> Syntax,
    range: &Range<usize>,
    unit: &str,
    blocks: Blocks<'_>,
    markup: Option<&Markup<'_>>,
) -> Edit {
    let line = text.place(range.start).line;
    let before = text.slice(text.line_start(line)..range.start);
    let after = text.slice(range.end..text.line_end(text.place(range.end).line));
    let start = range.start - (length(&before) - length(before.trim_end()));
    let end = range.end + (length(&after) - length(after.trim_start()));

    let is_code = markup.is_none_or(|markup| markup.has_brackets(range.start));
    let opening = last_opening(text, syntax, range.start, blocks).filter(|_| is_code);
    let is_empty = before.is_empty() && after.is_empty();
    let has_brackets = matches!(blocks, Blocks::Brackets | Blocks::Tags(_));
    let own = if has_brackets && is_empty && !starts_in_prose(text, syntax, line) {
        wanted(text, syntax, line, unit, &BTreeMap::new(), markup)
    } else {
        blocks.level(text, syntax, line, range.start, opening.is_some_and(is_opening))
    };
    let own_or = |other| if other == line { own.clone() } else { indentation(text, other) };
    match markup.and_then(|markup| markup.line_break(line, start, end)) {
        Some(Break::Pair(line)) => {
            let own = own_or(line);
            return Edit::new(start..end, format!("\n{own}{unit}\n{own}"));
        }
        Some(Break::Level(Level { line, is_deeper })) if opening.is_none() => {
            let unit = if is_deeper { unit } else { "" };
            return Edit::new(start..end, format!("\n{}{unit}", own_or(line)));
        }
        _ => {}
    }
    let closing = after.trim_start().chars().next();
    let closing = closing.filter(|character| is_code && opening_of(*character).is_some());
    let inserted = match (opening, closing) {
        (Some(opening), Some(closing)) if opening_of(closing) == Some(opening) => {
            format!("\n{own}{unit}\n{own}")
        }
        (Some(_), _) => format!("\n{own}{unit}"),
        (None, Some(closing)) if syntax(text.place(end)) == Syntax::Code => {
            let opening = opening_line(text, syntax, closing, start);
            let level = |line| blocks.level(text, syntax, line, text.line_end(line), true);
            format!("\n{}", opening.map_or(own, level))
        }
        _ => format!("\n{own}"),
    };
    Edit::new(start..end, inserted)
}

/// Returns the number of characters before the cursor in the text of a `new_line` edit. The cursor
/// belongs at the end of the first new line.
pub fn cursor_in_new_line(inserted: &str) -> usize {
    inserted.chars().skip(1).take_while(|character| *character != '\n').count() + 1
}

/// Returns the edit that indents a line for a closing bracket, which the user types at `position`.
/// Returns `None` if something else is before the position, or if no opening bracket matches.
pub fn before_closing(
    text: &Text,
    syntax: &impl Fn(Place) -> Syntax,
    position: usize,
    closing: char,
    blocks: Blocks<'_>,
) -> Option<Edit> {
    let line = text.place(position).line;
    let start = text.line_start(line);
    let before = text.slice(start..position);
    if !before.trim_start().is_empty() || starts_in_prose(text, syntax, line) {
        return None;
    }
    if blocks.markup(text, syntax).is_some_and(|markup| !markup.has_brackets(position)) {
        return None;
    }
    let opening = opening_line(text, syntax, closing, start)?;
    let level = blocks.level(text, syntax, opening, text.line_end(opening), true);
    replace(start, &before, &level)
}

/// Returns the edit that indents a line for the `>` of a tag, which the user types at `position`.
/// Returns `None` if the line has something before the tag, or if the tag belongs in no other line.
pub fn before_tag_end(
    text: &Text,
    syntax: &impl Fn(Place) -> Syntax,
    position: usize,
    tags: Tags,
) -> Option<Edit> {
    let line = text.place(position).line;
    let start = text.line_start(line);
    let before = text.slice(start..position);
    let before = before.trim_start();
    // The tag can start in this line, or above it.
    let is_end = matches!(before, "" | "/") || before.starts_with('<') && !before.contains('>');
    if !is_end {
        return None;
    }
    // The document as it will be, because the tag has its end only then.
    let mut whole = text.clone();
    whole.replace(position..position, ">");
    let markup = Markup::read(&whole, tags, syntax);
    let opening = markup.start_of(whole.first_letter(line)).filter(|opening| *opening < line)?;
    replace(start, &indentation(text, line), &indentation(text, opening))
}

/// Returns the edits that indent the lines by the lines above them. The indentation of a changed
/// line counts for the lines below it. A line that starts inside a comment or a string is skipped, and
/// so is one in an element that keeps its spaces.
pub fn indent(
    text: &Text,
    syntax: &impl Fn(Place) -> Syntax,
    lines: impl Iterator<Item = usize>,
    unit: &str,
    markup: Option<&Markup<'_>>,
) -> Vec<Edit> {
    let mut done = BTreeMap::new();
    let mut edits = Vec::new();
    let is_fixed = |line: usize| {
        starts_in_prose(text, syntax, line)
            || markup.is_some_and(|markup| markup.keeps_spaces(text.line_start(line)))
    };
    for line in lines.filter(|line| !is_fixed(*line)) {
        let new = wanted(text, syntax, line, unit, &done, markup);
        edits.extend(replace(text.line_start(line), &indentation(text, line), &new));
        done.insert(line, new);
    }
    edits
}

/// Returns the indentation of a line by the brackets and the tags above it. `done` has the new indentation of
/// lines that change at the same time.
fn wanted(
    text: &Text,
    syntax: &impl Fn(Place) -> Syntax,
    line: usize,
    unit: &str,
    done: &BTreeMap<usize, String>,
    markup: Option<&Markup<'_>>,
) -> String {
    let own = |line| done.get(&line).cloned().unwrap_or_else(|| indentation(text, line));
    let first = text.first_letter(line);
    let closing = text.slice(first..text.line_end(line)).chars().next();
    let is_code = markup.is_none_or(|markup| markup.has_brackets(first));
    let closing = closing.filter(|closing| {
        is_code && opening_of(*closing).is_some() && syntax(text.place(first)) == Syntax::Code
    });
    if let Some(closing) = closing
        && let Some(opening) = opening_line(text, syntax, closing, first)
    {
        return own(opening);
    }
    if let Some(line) = markup.and_then(|markup| markup.start_of(first)) {
        return own(line);
    }
    let mut above = (0..line).rev().filter(|line| !text.is_blank(*line)).peekable();
    let opens = is_code
        && above.peek().is_some_and(|line| {
            last_opening(text, syntax, text.line_end(*line), Blocks::Brackets).is_some()
        });
    if !opens
        && let Some((markup, above)) = markup.zip(above.peek())
        && let Some(level) = markup.below(*above, text.line_end(*above))
    {
        let unit = if level.is_deeper { unit } else { "" };
        return own(level.line) + unit;
    }
    let base = above.find(|line| !starts_in_prose(text, syntax, *line)).map_or_default(own);
    let base = if opens { base + unit } else { base };
    if closing.is_some() { base[outdent(&base, unit)..].to_owned() } else { base }
}

/// Returns the number of bytes at the start of an indentation that make up one unit.
pub fn outdent(indentation: &str, unit: &str) -> usize {
    if indentation.starts_with(unit) {
        return unit.len();
    }
    if indentation.starts_with('\t') {
        return 1;
    }
    let width = if unit == "\t" { TAB } else { unit.len() };
    indentation.bytes().take(width).take_while(|byte| *byte == b' ').count()
}

/// Returns the edit that changes the indentation of the line at `start`, or `None` if it is right
/// already. The edit keeps the common prefix.
fn replace(start: usize, old: &str, new: &str) -> Option<Edit> {
    let shared = old.chars().zip(new.chars()).take_while(|(old, new)| old == new).count();
    let range = start + shared..start + length(old);
    (old != new).then(|| Edit::new(range, new.chars().skip(shared).collect::<String>()))
}

/// Whether a line starts inside a comment or a string literal of several lines.
pub fn starts_in_prose(text: &Text, syntax: &impl Fn(Place) -> Syntax, line: usize) -> bool {
    let is_indented = text.first_letter(line) > text.line_start(line);
    if is_indented && syntax(Place { line, column: 0 }) != Syntax::Code {
        return true;
    }
    let above = line.checked_sub(1).map(|above| text.place(text.line_end(above)));
    above.is_some_and(|end| syntax(end) == Syntax::Literal)
}

/// Returns the opening bracket or the start of an indented block at the end of the code before a
/// position in its line, if there is one. Whitespace and comments after it are ignored.
fn last_opening(
    text: &Text,
    syntax: &impl Fn(Place) -> Syntax,
    position: usize,
    blocks: Blocks<'_>,
) -> Option<char> {
    let Place { line, column } = text.place(position);
    let before = text.slice(position - column..position);
    let mut letters = (0..column).rev().zip(before.char_indices().rev());
    let (column, (index, last)) = letters.find(|(column, (_, character))| {
        !character.is_whitespace() && syntax(Place { line, column: *column }) != Syntax::Comment
    })?;
    let is_code = syntax(Place { line, column }) == Syntax::Code;
    let word = before[..index + last.len_utf8()].rsplit(char::is_whitespace).next();
    let is_start = match blocks {
        Blocks::After(starts) => word.is_some_and(|word| starts.opens(word)),
        _ => false,
    };
    (is_code && (is_opening(last) || is_start)).then_some(last)
}

/// Returns the line of the opening bracket that matches a closing bracket at a position.
fn opening_line(
    text: &Text,
    syntax: &impl Fn(Place) -> Syntax,
    closing: char,
    position: usize,
) -> Option<usize> {
    let opening = opening_of(closing)?;
    let mut depth = 0;
    let mut position = position;
    for character in text.characters_before(position) {
        position -= 1;
        if character != opening && character != closing {
            continue;
        }
        let place = text.place(position);
        if syntax(place) != Syntax::Code {
            continue;
        }
        match depth {
            _ if character == closing => depth += 1,
            0 => return Some(place.line),
            _ => depth -= 1,
        }
    }
    None
}

const fn is_opening(character: char) -> bool {
    matches!(character, '{' | '(' | '[')
}

const fn opening_of(closing: char) -> Option<char> {
    match closing {
        '}' => Some('{'),
        ')' => Some('('),
        ']' => Some('['),
        _ => None,
    }
}

fn indentation(text: &Text, line: usize) -> String {
    text.slice(text.line_start(line)..text.first_letter(line))
}

fn length(text: &str) -> usize {
    text.chars().count()
}
