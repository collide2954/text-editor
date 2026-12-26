//! Conversion of the Markdown in the documentation of a language server.

use text_editor_protocol::{Form, Passage};

/// Reads the lines of a Markdown document. The result does not start or end with an empty passage, and
/// two of them never follow each other outside code.
pub fn read<'a>(lines: impl IntoIterator<Item = &'a str>) -> Vec<Passage> {
    let mut reader = Reader::default();
    lines.into_iter().for_each(|line| reader.read(line));
    reader.finish();
    while reader.passages.last().is_some_and(|last| last.text.is_empty()) {
        reader.passages.pop();
    }
    reader.passages
}

#[derive(Default)]
struct Reader<'a> {
    passages: Vec<Passage>,
    /// The lines of the paragraph so far, joined by spaces.
    paragraph: String,
    /// The sign that ends the code block.
    fence: Option<&'a str>,
    /// Whether an indented line belongs to an item of a list, and is not code.
    is_in_list: bool,
}

impl<'a> Reader<'a> {
    fn read(&mut self, line: &'a str) {
        let mark = line.trim();
        if let Some(fence) = self.fence {
            if mark == fence {
                self.fence = None;
                self.divide();
            } else {
                self.passages.push(code(line));
            }
        } else if let Some(fence) = fence(mark) {
            self.divide();
            self.fence = Some(fence);
        } else if mark.is_empty() || is_rule(mark) {
            self.divide();
        } else if let Some(title) = heading(mark) {
            self.divide();
            self.passages.push(Passage { form: Form::Heading, ..inline(title) });
            self.divide();
        } else if self.paragraph.is_empty() && !self.is_in_list && line.starts_with("    ") {
            self.passages.push(code(&line[4..]));
        } else {
            self.join(line, mark);
        }
    }

    /// Adds a line to the paragraph, or starts a new one with it.
    fn join(&mut self, line: &str, mark: &str) {
        let starts_item = is_item(mark);
        if starts_item || mark.starts_with(['|', '>']) {
            self.finish();
        }
        self.is_in_list |= starts_item;
        if !line.starts_with(' ') && self.paragraph.is_empty() {
            self.is_in_list = starts_item;
        }
        if self.paragraph.is_empty() {
            self.paragraph.push_str(line.trim_end());
        } else {
            self.paragraph.push(' ');
            self.paragraph.push_str(mark);
        }
        if line.ends_with("  ") || line.ends_with('\\') {
            self.paragraph.truncate(self.paragraph.trim_end_matches('\\').len());
            self.finish();
        }
    }

    fn finish(&mut self) {
        if !self.paragraph.is_empty() {
            self.passages.push(inline(&without_links(&self.paragraph)));
            self.paragraph.clear();
        }
    }

    /// Ends the paragraph and adds an empty line after it.
    fn divide(&mut self) {
        self.finish();
        if self.passages.last().is_some_and(|last| !last.text.is_empty()) {
            self.passages.push(Passage::default());
        }
    }
}

fn code(line: &str) -> Passage {
    Passage { text: line.trim_end().to_owned(), form: Form::Code, names: Vec::new() }
}

/// Returns the sign at the start of a line that opens a code block.
pub fn fence(mark: &str) -> Option<&str> {
    let length = |sign| mark.len() - mark.trim_start_matches(sign).len();
    let length = length('`').max(length('~'));
    (length >= 3).then(|| &mark[..length])
}

fn is_rule(mark: &str) -> bool {
    let is_only = |sign| mark.chars().all(|own| own == sign);
    mark.len() >= 3 && (is_only('-') || is_only('*') || is_only('_') || is_only('='))
}

fn heading(mark: &str) -> Option<&str> {
    let title = mark.trim_start_matches('#');
    let level = mark.len() - title.len();
    let title = title.strip_prefix(' ')?.trim();
    (1..=6).contains(&level).then(|| title.trim_end_matches('#').trim_end())
}

fn is_item(mark: &str) -> bool {
    let number = mark.trim_start_matches(|own: char| own.is_ascii_digit());
    let is_number = number.len() < mark.len() && number.starts_with([')', '.']);
    let rest = if is_number { &number[1..] } else { mark.trim_start_matches(['-', '*', '+']) };
    rest.starts_with(' ') && (is_number || mark.len() - rest.len() == 1)
}

/// Removes the signs around code and emphasized text, and stores where the code is.
fn inline(markdown: &str) -> Passage {
    let mut passage = Passage::default();
    let (mut rest, mut length) = (markdown, 0);
    let (mut signs, mut has_bracket) = (Vec::<&str>::new(), false);
    while let Some(first) = rest.chars().next() {
        let before = passage.text.chars().next_back();
        if let Some((name, after)) = quoted(rest) {
            passage.text.push_str(name);
            let end = length + name.chars().count();
            passage.names.push(length..end);
            (rest, length) = (after, end);
            if has_bracket {
                rest = rest.strip_prefix(']').unwrap_or(rest);
                has_bracket = false;
            }
            continue;
        }
        if rest.starts_with("[`") && quoted(&rest[1..]).is_some_and(|(_, end)| end.starts_with(']'))
        {
            // The name of an item without its address.
            (rest, has_bracket) = (&rest[1..], true);
            continue;
        }
        let open = signs.last().copied().filter(|sign| rest.starts_with(sign));
        let known = ["**", "*"].into_iter().find(|sign| rest.starts_with(sign));
        if let Some(sign) = open.or(known) {
            let after = &rest[sign.len()..];
            let is_start = !before.is_some_and(char::is_alphanumeric) && after.starts_with(is_near);
            if open.is_some() && before.is_some_and(is_near) {
                signs.pop();
                rest = after;
                continue;
            }
            if is_start && closes(after, sign) {
                signs.push(sign);
                rest = after;
                continue;
            }
        }
        let (letter, size) = letter(rest).unwrap_or((first, first.len_utf8()));
        passage.text.push(letter);
        length += 1;
        rest = &rest[size..];
    }
    passage
}

/// Whether a letter can be directly inside of the signs around an emphasized text.
const fn is_near(letter: char) -> bool {
    !letter.is_whitespace() && letter != '*'
}

/// Whether asterisks later in the text end the emphasized part.
fn closes(text: &str, sign: &str) -> bool {
    let mut ends = text.match_indices(sign);
    ends.any(|(at, _)| {
        let is_alone = !text[at + sign.len()..]
            .starts_with(|next: char| next == '*' && sign.len() == 1 || next.is_alphanumeric());
        is_alone && text[..at].chars().next_back().is_some_and(is_near)
    })
}

/// Returns the code between two backticks at the start of a line, and the rest of the line.
fn quoted(text: &str) -> Option<(&str, &str)> {
    let length = text.len() - text.trim_start_matches('`').len();
    let (sign, inner) = text.split_at_checked(length).filter(|(sign, _)| !sign.is_empty())?;
    let mut at = 0;
    loop {
        let start = at + inner[at..].find('`')?;
        let rest = inner[start..].trim_start_matches('`');
        let end = inner.len() - rest.len();
        if end - start == sign.len() {
            let own = &inner[..start];
            let bare = own.strip_prefix(' ').and_then(|own| own.strip_suffix(' '));
            return Some((bare.filter(|bare| !bare.is_empty()).unwrap_or(own), rest));
        }
        at = end;
    }
}

/// Returns the letter that an escape at the start of a text stands for, and the length of the escape.
fn letter(text: &str) -> Option<(char, usize)> {
    let named = [("&nbsp;", ' '), ("&lt;", '<'), ("&gt;", '>'), ("&amp;", '&'), ("&quot;", '"')];
    if let Some((name, letter)) = named.iter().find(|(name, _)| text.starts_with(name)) {
        return Some((*letter, name.len()));
    }
    let after = text.strip_prefix('\\')?.chars().next()?;
    after.is_ascii_punctuation().then_some((after, 2))
}

/// Replaces each link with its text, because URLs are long. Inline code is unchanged, because it can
/// look like a link.
fn without_links(line: &str) -> String {
    let is_code = |before: &str| before.matches('`').count() % 2 == 1;
    let (mut rest, mut kept) = (line, String::new());
    while let Some(middle) = rest.find("](") {
        let end = closing(&rest[middle + 2..]).map_or(rest.len(), |end| middle + 2 + end + 1);
        match opening(&rest[..middle]).filter(|&start| !is_code(&rest[..start])) {
            Some(start) => kept.extend([&rest[..start], &rest[start + 1..middle]]),
            None => kept.push_str(&rest[..end]),
        }
        rest = &rest[end..];
    }
    kept + rest
}

/// Returns the index of the `)` that ends the URL of a link. The URL can contain pairs of
/// parentheses. If they are unbalanced, the first `)` ends it.
fn closing(text: &str) -> Option<usize> {
    let mut open = 0;
    let end = text.char_indices().find_map(|(index, c)| {
        match c {
            '(' => open += 1,
            ')' if open == 0 => return Some(index),
            ')' => open -= 1,
            _ => {}
        }
        None
    });
    end.or_else(|| text.find(')'))
}

/// Returns the index of the last `[` without a matching `]`.
fn opening(text: &str) -> Option<usize> {
    let mut closed = 0;
    text.char_indices().rev().find_map(|(index, c)| {
        match c {
            ']' => closed += 1,
            '[' if closed == 0 => return Some(index),
            '[' => closed -= 1,
            _ => {}
        }
        None
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Returns each passage as text, with a sign for its form and the names in angle brackets.
    fn shown(markdown: &str) -> Vec<String> {
        let show = |passage: Passage| {
            let mut letters: Vec<_> = passage.text.chars().map(String::from).collect();
            for name in &passage.names {
                letters[name.start].insert(0, '<');
                letters[name.end - 1].push('>');
            }
            let sign = match passage.form {
                Form::Text => "",
                Form::Heading => "# ",
                Form::Code => "| ",
            };
            format!("{sign}{}", letters.concat())
        };
        read(markdown.lines()).into_iter().map(show).collect()
    }

    #[test]
    fn a_paragraph_becomes_one_line() {
        let text = "\nCreates an iterator\nwhich `yields` elements.\n\n\n---\nOne line,  \nand another\\\none.\n";
        let expected = [
            "Creates an iterator which <yields> elements.",
            "",
            "One line,",
            "and another",
            "one.",
        ];
        assert_eq!(shown(text), expected);
    }

    #[test]
    fn headings_code_and_lists_keep_their_lines() {
        let text = "Text\n# Examples #\n```rust\nlet a = 1;\n\n  b();\n```\nAnd:\n- one\n  goes on\n- two\n\n    more\n1. three\n\nEnd\n\n    indented()\n";
        let expected = [
            "Text",
            "",
            "# Examples",
            "",
            "| let a = 1;",
            "| ",
            "|   b();",
            "",
            "And:",
            "- one goes on",
            "- two",
            "",
            "    more",
            "1. three",
            "",
            "End",
            "",
            "| indented()",
        ];
        assert_eq!(shown(text), expected);
    }

    #[test]
    fn the_signs_around_words_go_away() {
        for (text, expected) in [
            ("**Note**: `a ** b` is **very** long", "Note: <a ** b> is very long"),
            ("Not *this* one, **but *that*** (*or* it*s*)", "Not this one, but that (or it*s*)"),
            ("5*3*2, a * b * c, *x and 2*", "5*3*2, a * b * c, x and 2"),
            ("*args and **kwargs or 2 ** 3 ** 4", "*args and **kwargs or 2 ** 3 ** 4"),
            ("See [`Vec`], [`None`](https://a.b/c) and [this](x).", "See <Vec>, <None> and this."),
            ("``a`b`` and `` ` `` and ` it", "<a`b> and <`> and ` it"),
            (r"a\_b &lt;c&gt;&nbsp;\d", r"a_b <c> \d"),
            ("#[derive] #1", "#[derive] #1"),
        ] {
            assert_eq!(shown(text), [expected], "{text}");
        }
    }

    #[test]
    fn the_address_of_a_link_can_have_brackets() {
        let words = [
            ("See [Trie](https://a.b/Trie_(tree)) for (more).", "See Trie for (more)."),
            ("See [Trie](https://a.b/Trie_(tree) for more.", "See Trie for more."),
            ("See [Trie](https://a.b/Trie", "See Trie"),
        ];
        for (line, expected) in words {
            assert_eq!(without_links(line), expected);
        }
    }
}
