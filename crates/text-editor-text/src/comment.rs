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

/// Returns the edits that comment out the lines, or uncomment them if all of them are comments.
/// Blank lines are skipped, unless all lines are blank. `sign` is the line comment prefix.
pub fn toggle(text: &Text, lines: &BTreeSet<usize>, sign: &str) -> Vec<Edit> {
    let lines = lines.iter().map(|&line| {
        let content = text.line(line).unwrap_or_default();
        let letters = content.trim_start();
        let space = content[..content.len() - letters.len()].to_owned();
        (text.line_start(line), space, letters.to_owned())
    });
    let (empty, filled): (Vec<_>, Vec<_>) = lines.partition(|(_, _, letters)| letters.is_empty());
    let lines = if filled.is_empty() { empty } else { filled };
    if lines.iter().all(|(_, _, letters)| is_comment(letters, sign)) {
        let edits = lines.iter().map(|(start, space, letters)| {
            let start = start + space.chars().count();
            let has_space = letters[sign.len()..].starts_with(' ');
            Edit::new(start..start + sign.chars().count() + usize::from(has_space), "")
        });
        return edits.collect();
    }
    let shared = |one: &str, other: &str| {
        one.chars().zip(other.chars()).take_while(|(one, other)| one == other).count()
    };
    let first = lines.first().map_or("", |(_, space, _)| space);
    let column = lines.iter().map(|(_, space, _)| shared(first, space)).min().unwrap_or(0);
    let edit = |start: &usize| Edit::new(start + column..start + column, format!("{sign} "));
    lines.iter().map(|(start, _, _)| edit(start)).collect()
}

/// Whether a line starts with a removable line comment prefix. Doc comments such as `///` and `//!`
/// count as code, because they would be invalid without the prefix. So do compiler directives.
fn is_comment(letters: &str, sign: &str) -> bool {
    let Some(after) = letters.strip_prefix(sign) else { return false };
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
