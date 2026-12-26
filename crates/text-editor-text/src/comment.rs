use std::collections::BTreeSet;

use crate::{Edit, Selection, Text};

/// Returns the lines that the selections cover. A selection of several lines that ends in the first
/// column does not include its last line.
pub fn lines(text: &Text, selections: impl Iterator<Item = Selection>) -> BTreeSet<usize> {
    let lines = selections.flat_map(|selection| {
        let range = selection.range();
        let (first, end) = (text.place(range.start).line, text.place(range.end));
        let leaves_last = end.line > first && end.column == 0;
        first..=end.line - usize::from(leaves_last)
    });
    lines.collect()
}

/// The delimiters of a comment. For a line comment, `end` is empty.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Signs<'a> {
    pub start: &'a str,
    pub end: &'a str,
}

impl<'a> Signs<'a> {
    pub const fn line(start: &'a str) -> Self {
        Self { start, end: "" }
    }
}

/// Returns the edits that comment out the lines, or uncomment them if all of them are comments. Each
/// line becomes a comment of its own. Blank lines are skipped, unless all lines are blank.
pub fn toggle(text: &Text, lines: &BTreeSet<usize>, signs: Signs<'_>) -> Vec<Edit> {
    let Signs { start: sign, end } = signs;
    let lines = lines.iter().map(|&line| {
        let content = text.line(line).unwrap_or_default();
        let letters = content.trim_start();
        let letters = if end.is_empty() { letters } else { letters.trim_end() };
        let space = content[..content.len() - content.trim_start().len()].to_owned();
        (text.line_start(line), space, letters.to_owned())
    });
    let (empty, filled): (Vec<_>, Vec<_>) = lines.partition(|(_, _, letters)| letters.is_empty());
    let lines = if filled.is_empty() { empty } else { filled };
    if lines.iter().all(|(_, _, letters)| is_comment(letters, signs)) {
        let edits = lines.iter().flat_map(|(start, space, letters)| {
            let start = start + space.chars().count();
            let content = &letters[sign.len()..letters.len() - end.len()];
            let has_space = content.starts_with(' ');
            let before = start..start + sign.chars().count() + usize::from(has_space);
            let last = start + letters.chars().count();
            let has_space = content.len() > 1 && content.ends_with(' ');
            let after = last - end.chars().count() - usize::from(has_space)..last;
            let edits = [Edit::new(before, ""), Edit::new(after, "")];
            edits.into_iter().take(if end.is_empty() { 1 } else { 2 })
        });
        return edits.collect();
    }
    let shared = |one: &str, other: &str| {
        one.chars().zip(other.chars()).take_while(|(one, other)| one == other).count()
    };
    let first = lines.first().map_or("", |(_, space, _)| space);
    let column = lines.iter().map(|(_, space, _)| shared(first, space)).min().unwrap_or(0);
    let edits = lines.iter().flat_map(|(start, space, letters)| {
        let first = start + column;
        let last = start + space.chars().count() + letters.chars().count();
        if end.is_empty() {
            vec![Edit::new(first..first, format!("{sign} "))]
        } else if letters.is_empty() {
            vec![Edit::new(first..first, format!("{sign}  {end}"))]
        } else {
            vec![
                Edit::new(first..first, format!("{sign} ")),
                Edit::new(last..last, format!(" {end}")),
            ]
        }
    });
    edits.collect()
}

/// Whether a line is a removable comment. Doc comments such as `///` and `//!` count as code, because
/// they would be invalid without the prefix. So do compiler directives.
fn is_comment(letters: &str, Signs { start: sign, end }: Signs<'_>) -> bool {
    let Some(after) = letters.strip_prefix(sign) else { return false };
    if !end.is_empty() {
        return after.ends_with(end);
    }
    let next = after.chars().next();
    let is_documentation = next.is_some() && (next == Some('!') || next == sign.chars().last());
    !is_documentation && !is_directive(after)
}

/// Whether the text directly after the comment prefix is a compiler directive, such as
/// `go:build linux`. The rule is `[a-z0-9]+:[a-z0-9]`, as in `gofmt`.
fn is_directive(after: &str) -> bool {
    let is_part = |letter: char| letter.is_ascii_lowercase() || letter.is_ascii_digit();
    let rest = after.trim_start_matches(is_part);
    rest.len() < after.len() && rest.strip_prefix(':').is_some_and(|rest| rest.starts_with(is_part))
}
