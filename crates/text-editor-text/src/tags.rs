//! The elements of HTML and JSX. Indentation and comments follow them and the brackets.

use std::ops::Range;

use serde::{Deserialize, Serialize};

use crate::comment::Signs;
use crate::{Place, Syntax, Text};

/// The syntax of the tags in a language.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Tags {
    Html,
    /// Tags between JavaScript or TypeScript code.
    Jsx,
}

/// HTML elements without content and without a closing tag.
const EMPTY: [&str; 14] = [
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source",
    "track", "wbr",
];
/// HTML elements with an optional closing tag. The next element of the same group ends them.
const GROUPS: [&[&str]; 6] = [&["li"], &["p"], &["option"], &["tr"], &["td", "th"], &["dt", "dd"]];
/// The HTML elements that end a paragraph without its closing tag.
const AFTER_PARAGRAPH: [&str; 28] = [
    "address",
    "article",
    "aside",
    "blockquote",
    "details",
    "dialog",
    "div",
    "dl",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "main",
    "menu",
    "nav",
    "ol",
    "pre",
    "section",
    "table",
    "ul",
];
/// The keywords of JavaScript that a JSX element can follow.
const BEFORE_ELEMENT: [&str; 4] = ["return", "default", "yield", "case"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Form {
    Opening,
    Closing,
    /// A tag without content, such as `<br>` or `<A />`.
    Single,
}

/// A tag, which can cover several lines.
#[derive(Debug)]
struct Tag {
    range: Range<usize>,
    name: String,
    form: Form,
    /// Whether the tag has its `>`.
    is_whole: bool,
    /// The opening tag of a closing tag. For an opening tag, it is the element that this tag ends
    /// without a closing tag.
    partner: Option<usize>,
    /// The innermost tag with this tag in an attribute.
    outer: Option<usize>,
    /// The innermost open element before the tag, without the ones that the tag ends.
    parent: Option<usize>,
    /// The innermost open element after the tag.
    open: Option<usize>,
}

/// The content of an HTML element that is not HTML, or in which each space counts.
#[derive(Debug)]
struct Region {
    range: Range<usize>,
    /// The index of the opening tag.
    tag: usize,
}

/// The line that another line gets its indentation from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Level {
    pub line: usize,
    /// Whether the other line is one unit deeper.
    pub is_deeper: bool,
}

/// The result of a line break between tags.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Break {
    Level(Level),
    /// The break is directly between an opening tag, which starts in this line, and its closing tag.
    Pair(usize),
}

/// The tags of a document.
#[derive(Debug)]
pub struct Markup<'a> {
    text: &'a Text,
    language: Tags,
    letters: Vec<char>,
    /// The tags in the order of their start.
    tags: Vec<Tag>,
    regions: Vec<Region>,
}

impl<'a> Markup<'a> {
    pub fn read(text: &'a Text, language: Tags, syntax: &impl Fn(Place) -> Syntax) -> Self {
        let letters = text.to_string().chars().collect();
        let mut markup = Self { text, language, letters, tags: Vec::new(), regions: Vec::new() };
        match language {
            Tags::Html => markup.read_html(),
            Tags::Jsx => markup.read_jsx(syntax),
        }
        markup.link();
        markup
    }

    fn read_html(&mut self) {
        let mut at = 0;
        while let Some(start) = self.find(at, '<') {
            let next = self.letters.get(start + 1);
            if self.has(start, "<!--") {
                at = self.after(start + 4, "-->");
                continue;
            }
            if matches!(next, Some('!' | '?')) {
                at = self.after(start + 2, ">");
                continue;
            }
            at = start + 1;
            let Some(mut tag) = self.tag_from(start, |_| Syntax::Code) else { continue };
            tag.name.make_ascii_lowercase();
            if tag.form == Form::Opening && EMPTY.contains(&tag.name.as_str()) {
                tag.form = Form::Single;
            }
            at = tag.range.end;
            let has_region = matches!(tag.name.as_str(), "script" | "style" | "textarea" | "pre");
            if has_region && tag.form == Form::Opening && tag.is_whole {
                let end = self.closing_tag(at, &tag.name);
                self.regions.push(Region { range: at..end, tag: self.tags.len() });
                // `pre` contains other elements.
                if tag.name != "pre" {
                    at = end;
                }
            }
            self.tags.push(tag);
        }
    }

    fn read_jsx(&mut self, syntax: &impl Fn(Place) -> Syntax) {
        let text = self.text;
        let syntax = |position| syntax(text.place(position));
        let mut at = 0;
        while let Some(start) = self.find(at, '<') {
            at = start + 1;
            if syntax(start) != Syntax::Code {
                continue;
            }
            let is_tag = match self.letters.get(at) {
                Some('/') => true,
                Some('>') => self.can_start_element(start),
                Some(_) => match syntax(at) {
                    Syntax::Tag => true,
                    Syntax::Code => self.can_start_element(start),
                    Syntax::Comment | Syntax::Literal => false,
                },
                None => false,
            };
            if is_tag && let Some(tag) = self.tag_from(start, syntax) {
                self.tags.push(tag);
            }
        }
    }

    /// Whether `<` at a position in JavaScript can be the start of an element. After a value, it is a
    /// comparison or the start of type arguments.
    fn can_start_element(&self, start: usize) -> bool {
        let before = &self.letters[..start];
        let Some(last) = before.iter().rposition(|letter| !letter.is_whitespace()) else {
            return true;
        };
        if !is_name(before[last]) {
            return !matches!(before[last], ')' | ']' | '"' | '\'' | '`');
        }
        let word = before[..=last].iter().rposition(|letter| !is_name(*letter));
        let word: String = before[word.map_or(0, |word| word + 1)..=last].iter().collect();
        BEFORE_ELEMENT.contains(&word.as_str())
    }

    /// Returns the tag that starts at a position, if there is one.
    fn tag_from(&self, start: usize, syntax: impl Fn(usize) -> Syntax) -> Option<Tag> {
        let is_closing = self.letters.get(start + 1) == Some(&'/');
        let from = start + 1 + usize::from(is_closing);
        let rest = self.letters.get(from..)?;
        let name: String = rest.iter().take_while(|letter| is_name(**letter)).collect();
        let first = name.chars().next();
        let is_fragment =
            self.language == Tags::Jsx && first.is_none() && rest.first() == Some(&'>');
        if !is_fragment && !first.is_some_and(|first| first.is_alphabetic() || first == '_') {
            return None;
        }
        let after_name = from + name.chars().count();
        // A type parameter, such as `<T,>` or `<T = A>`, has another character after its name.
        let is_end = |letter: &char| letter.is_whitespace() || matches!(letter, '>' | '/' | '<');
        if !self.letters.get(after_name).is_none_or(is_end) {
            return None;
        }
        let (end, is_whole) = self.end_of_tag(after_name, syntax);
        let form = if is_closing {
            Form::Closing
        } else if is_whole && self.letters[end - 2] == '/' {
            Form::Single
        } else {
            Form::Opening
        };
        let (partner, outer, parent, open) = (None, None, None, None);
        Some(Tag { range: start..end, name, form, is_whole, partner, outer, parent, open })
    }

    /// Returns the end of a tag, and whether it has a `>`. Without one, it ends at the next tag, or
    /// beyond the end of the document.
    fn end_of_tag(&self, from: usize, syntax: impl Fn(usize) -> Syntax) -> (usize, bool) {
        let (mut quote, mut braces, mut types) = (None, 0_usize, 0_usize);
        for position in from..self.letters.len() {
            let letter = self.letters[position];
            if braces > 0 {
                let is_code = matches!(letter, '{' | '}') && syntax(position) == Syntax::Code;
                match letter {
                    '{' if is_code => braces += 1,
                    '}' if is_code => braces -= 1,
                    _ => {}
                }
                continue;
            }
            match (quote, letter) {
                (Some(open), _) if letter == open => quote = None,
                (None, '"' | '\'') if self.last_before(position) == Some('=') => {
                    quote = Some(letter);
                }
                (None, '{') if self.language == Tags::Jsx => braces = 1,
                // The type arguments of a component, such as `<List<string> items={a}>`.
                (None, '<') if position == from && self.language == Tags::Jsx => types = 1,
                (None, '<') if types > 0 => types += 1,
                (None, '>') if types > 0 => types -= 1,
                (None, '<') => return (position, false),
                (None, '>') => return (position + 1, true),
                _ => {}
            }
        }
        (self.letters.len() + 1, false)
    }

    fn last_before(&self, position: usize) -> Option<char> {
        self.letters[..position].iter().rev().find(|letter| !letter.is_whitespace()).copied()
    }

    /// Finds the partner and the surroundings of each tag.
    fn link(&mut self) {
        let (mut open, mut around): (Vec<usize>, Vec<usize>) = (Vec::new(), Vec::new());
        for index in 0..self.tags.len() {
            let start = self.tags[index].range.start;
            while around.pop_if(|last| self.tags[*last].range.end <= start).is_some() {}
            let outer = around.last().copied();
            around.push(index);
            let name = &self.tags[index].name;
            let form = self.tags[index].form;
            let mut partner = None;
            match form {
                Form::Opening => {
                    let is_over = |last: &mut usize| {
                        self.language == Tags::Html && ends(name, &self.tags[*last].name)
                    };
                    partner = open.pop_if(is_over);
                }
                Form::Closing => {
                    if let Some(depth) = open.iter().rposition(|tag| self.tags[*tag].name == *name)
                    {
                        partner = Some(open[depth]);
                        open.truncate(depth);
                    }
                }
                Form::Single => {}
            }
            let parent = open.last().copied();
            if form == Form::Opening {
                open.push(index);
            }
            let tag = &mut self.tags[index];
            (tag.partner, tag.outer, tag.parent) = (partner, outer, parent);
            tag.open = open.last().copied();
        }
    }

    fn find(&self, from: usize, wanted: char) -> Option<usize> {
        let rest = self.letters.get(from..)?;
        rest.iter().position(|letter| *letter == wanted).map(|found| from + found)
    }

    fn has(&self, position: usize, wanted: &str) -> bool {
        let mut letters = self.letters[position..].iter();
        wanted
            .chars()
            .all(|wanted| letters.next().is_some_and(|letter| letter.eq_ignore_ascii_case(&wanted)))
    }

    /// Returns the position after the next occurrence of a string, or the end of the document.
    fn after(&self, from: usize, wanted: &str) -> usize {
        let first = wanted.chars().next().unwrap_or_default();
        let mut at = from;
        while let Some(found) = self.find(at, first) {
            if self.has(found, wanted) {
                return found + wanted.chars().count();
            }
            at = found + 1;
        }
        self.letters.len()
    }

    /// Returns the start of the next closing tag with a name. An element without one lasts beyond the
    /// end of the document.
    fn closing_tag(&self, from: usize, name: &str) -> usize {
        let wanted = format!("</{name}");
        let mut at = from;
        while let Some(found) = self.find(at, '<') {
            if self.has(found, &wanted) {
                return found;
            }
            at = found + 1;
        }
        self.letters.len() + 1
    }

    fn line(&self, position: usize) -> usize {
        self.text.place(position).line
    }

    /// Returns the last tag that starts before a position.
    fn last(&self, position: usize) -> Option<usize> {
        self.tags.partition_point(|tag| tag.range.start < position).checked_sub(1)
    }

    /// Returns the innermost tag around a position.
    fn around(&self, position: usize) -> Option<&Tag> {
        let mut index = self.last(position);
        while let Some(tag) = index.map(|index| &self.tags[index]) {
            if tag.range.end > position {
                return Some(tag);
            }
            index = tag.outer;
        }
        None
    }

    /// Returns the innermost element that is open at a position.
    fn open(&self, position: usize) -> Option<usize> {
        let mut open = self.tags[self.last(position)?].open;
        // The content of an element starts after its opening tag.
        while let Some(index) = open.filter(|index| self.tags[*index].range.end > position) {
            open = self.tags[index].parent;
        }
        open
    }

    fn region(&self, position: usize) -> Option<&Region> {
        self.regions.iter().rfind(|region| region.range.contains(&position))
    }

    fn name(&self, region: &Region) -> &str {
        &self.tags[region.tag].name
    }

    /// Whether the brackets at a position belong to code. Those in the text of an HTML document do
    /// not count.
    pub fn has_brackets(&self, position: usize) -> bool {
        let is_code = |region| matches!(self.name(region), "script" | "style");
        self.language == Tags::Jsx || self.region(position).is_some_and(is_code)
    }

    /// Whether the spaces at a position belong to the content of an element.
    pub fn keeps_spaces(&self, position: usize) -> bool {
        let is_verbatim = |region| matches!(self.name(region), "pre" | "textarea");
        self.region(position).is_some_and(is_verbatim)
    }

    /// Returns the line with the start of what ends at a position, which is the first letter of a
    /// line. This is the element of a closing tag, or a tag of several lines with its `>` here.
    pub fn start_of(&self, position: usize) -> Option<usize> {
        let last = self.last(position + 1).map(|last| &self.tags[last]);
        if let Some(tag) = last.filter(|tag| tag.range.start == position) {
            return tag.partner.map(|partner| self.line(self.tags[partner].range.start));
        }
        let tag = self.around(position).filter(|tag| tag.is_whole)?;
        let end = tag.range.end - 1;
        let is_end = position == end || position + 1 == end && self.letters[position] == '/';
        is_end.then(|| self.line(tag.range.start))
    }

    /// Returns the level of a line below a line of code, which ends at `end`. Returns `None` if it is
    /// the level of that line.
    pub fn below(&self, above: usize, end: usize) -> Option<Level> {
        let open = self.open(end).map(|open| &self.tags[open]);
        if let Some(tag) = open.filter(|tag| tag.is_whole && self.line(tag.range.end - 1) == above)
        {
            return Some(Level { line: self.line(tag.range.start), is_deeper: true });
        }
        let start = self.text.line_start(above);
        if self.around(end).is_some_and(|tag| tag.range.start >= start) {
            return Some(Level { line: above, is_deeper: true });
        }
        let first = self.text.first_letter(above);
        let mut index = self.last(end);
        while let Some(tag) = index.map(|index| &self.tags[index]) {
            let begin = match tag.form {
                Form::Closing => tag.partner.map(|partner| self.tags[partner].range.start),
                Form::Single => Some(tag.range.start),
                Form::Opening => None,
            };
            let ends_here = (start..=end).contains(&tag.range.end) && tag.range.end > start;
            if let Some(begin) = begin.filter(|begin| ends_here && *begin < start) {
                // The line of a closing tag has the right level already.
                let is_first = tag.range.start == first;
                return (!is_first).then(|| Level { line: self.line(begin), is_deeper: false });
            }
            // Only the tags around the start of the line can end in it now.
            index = if tag.range.start < start {
                tag.outer
            } else {
                index.and_then(|i| i.checked_sub(1))
            };
        }
        None
    }

    /// Returns the level of the new line after a line break in `line`, which replaces the spaces
    /// between two positions. Returns `None` if it is the level of `line`, or if brackets determine
    /// it.
    pub fn line_break(&self, line: usize, start: usize, end: usize) -> Option<Break> {
        let next = self.last(end + 1).map(|last| &self.tags[last]);
        let next = next.filter(|tag| tag.range.start == end && tag.form == Form::Closing);
        if let Some(opening) = next.and_then(|tag| tag.partner).map(|partner| &self.tags[partner]) {
            let first = self.line(opening.range.start);
            let is_pair = opening.is_whole && opening.range.end == start;
            let level = Level { line: first, is_deeper: false };
            return Some(if is_pair { Break::Pair(first) } else { Break::Level(level) });
        }
        if end < self.text.line_end(self.line(end))
            && let Some(first) = self.start_of(end)
        {
            return Some(Break::Level(Level { line: first, is_deeper: false }));
        }
        if self.keeps_spaces(start) {
            return None;
        }
        self.below(line, start).map(Break::Level)
    }

    /// Returns the comment delimiters at the start of a line. Returns `None` if they are the ones of
    /// the document itself.
    pub fn signs(&self, line: usize, syntax: &impl Fn(Place) -> Syntax) -> Option<Signs<'static>> {
        let first = self.text.first_letter(line);
        match self.language {
            Tags::Html => match self.name(self.region(first)?) {
                "script" => Some(Signs { start: "//", end: "" }),
                "style" => Some(Signs { start: "/*", end: "*/" }),
                _ => None,
            },
            Tags::Jsx => {
                let signs = Signs { start: "{/*", end: "*/}" };
                // A tag that became a comment can leave its element without an end.
                let line = self.text.line(line).unwrap_or_default();
                let line = line.trim();
                let is_comment = line.starts_with(signs.start) && line.ends_with(signs.end);
                (is_comment || self.is_child(first, syntax)).then_some(signs)
            }
        }
    }

    /// Whether a position is directly in the content of a JSX element, and not in code in braces.
    fn is_child(&self, position: usize, syntax: &impl Fn(Place) -> Syntax) -> bool {
        let Some(open) = self.open(position) else { return false };
        let element = &self.tags[open].range;
        let is_closed = |tag: &Tag| tag.form == Form::Closing && tag.partner == Some(open);
        if self.around(position).is_some_and(|tag| tag.range.start > element.start)
            || !self.tags[open..].iter().any(is_closed)
        {
            return false;
        }
        let mut depth = 0_usize;
        for place in (element.end..position).rev() {
            let letter = self.letters[place];
            if !matches!(letter, '{' | '}') || syntax(self.text.place(place)) != Syntax::Code {
                continue;
            }
            match (letter, depth) {
                ('}', _) => depth += 1,
                (_, 0) => return false,
                _ => depth -= 1,
            }
        }
        true
    }
}

const fn is_name(letter: char) -> bool {
    letter.is_ascii_alphanumeric()
        || matches!(letter, '-' | '_' | ':' | '.' | '$')
        || !letter.is_ascii()
}

/// Whether the start of an HTML element ends another one without its closing tag.
fn ends(new: &str, open: &str) -> bool {
    open == "p" && AFTER_PARAGRAPH.contains(&new)
        || GROUPS.iter().any(|group| group.contains(&new) && group.contains(&open))
}
