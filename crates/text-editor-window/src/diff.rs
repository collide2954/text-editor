use std::hash::{DefaultHasher, Hasher};
use std::ops::{Range, RangeInclusive};

use text_editor_text::{Change, Edit, MOST_DIFFERENCES, Text, matches};

/// Number of hunks before and after the cursor that are compared word by word.
const DETAILED: usize = 100;
/// Maximum size of a hunk that is compared word by word, in bytes.
const LONGEST: usize = 20_000;

/// Splits a change into small edits with the same result, so that a cursor keeps its position in
/// the text. A long hunk, or one far from `cursor`, becomes a single edit of whole lines. Returns
/// `None` if the change is outside the text.
pub fn smallest(change: &Change, text: &Text, cursor: usize) -> Option<Change> {
    if change.edits().last().is_some_and(|edit| edit.range.end > text.len()) {
        return None;
    }
    let mut changed = Vec::new();
    for edit in change.edits() {
        let old = text.slice(edit.range.clone());
        let old: Vec<_> = old.split_inclusive('\n').collect();
        let new: Vec<_> = edit.text.split_inclusive('\n').collect();
        let mut start = edit.range.start;
        for (old_part, new_part) in line_parts(&old, &new) {
            let (old, new) = (&old[old_part], &new[new_part]);
            if old != new {
                changed.push((start, old.concat(), new.concat()));
            }
            start += length(old);
        }
    }
    let near = changed.partition_point(|(start, ..)| *start <= cursor);
    let mut edits = Vec::new();
    for (index, (start, old, new)) in changed.into_iter().enumerate() {
        if index.abs_diff(near) <= DETAILED && old.len().max(new.len()) <= LONGEST {
            compare_words(start, &old, &new, &mut edits);
        } else {
            edits.push(Edit::new(start..start + old.chars().count(), new));
        }
    }
    Change::new(edits).ok()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiffKind {
    /// The name of a file with a line number, or a message.
    Note,
    Old,
    New,
}

/// A line of a diff for the user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffLine {
    pub kind: DiffKind,
    /// The line without a sign for its kind.
    pub text: String,
}

/// Neighboring lines of a document that a change replaces.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hunk {
    /// The number of the first line, from 0.
    pub line: usize,
    pub old: Vec<String>,
    pub new: Vec<String>,
}

/// Returns the lines that a change replaces, or `None` if the change is outside the text.
pub fn hunks(change: &Change, text: &Text) -> Option<Vec<Hunk>> {
    let change = smallest(change, text, 0)?;
    let mut groups: Vec<(RangeInclusive<usize>, Vec<&Edit>)> = Vec::new();
    for edit in change.edits() {
        let (start, end) = (text.place(edit.range.start).line, text.place(edit.range.end).line);
        match groups.last_mut() {
            Some((lines, edits)) if start <= *lines.end() => {
                *lines = *lines.start()..=end;
                edits.push(edit);
            }
            _ => groups.push((start..=end, vec![edit])),
        }
    }
    let hunks = groups.into_iter().map(|(lines, edits)| {
        let range = text.line_start(*lines.start())..text.line_end(*lines.end());
        let (mut new, mut at) = (String::new(), range.start);
        for edit in edits {
            new += &text.slice(at..edit.range.start);
            new += &edit.text;
            at = edit.range.end;
        }
        new += &text.slice(at..range.end);
        without_equal_ends(*lines.start(), &text.slice(range), &new)
    });
    Some(hunks.collect())
}

/// Returns two versions of some lines without the lines at the start and at the end that are equal.
fn without_equal_ends(line: usize, old: &str, new: &str) -> Hunk {
    let (old, new): (Vec<_>, Vec<_>) = (old.split('\n').collect(), new.split('\n').collect());
    let same = old.iter().zip(&new).take_while(|(old, new)| old == new).count();
    let (old, new) = (&old[same..], &new[same..]);
    let pairs = old.iter().rev().zip(new.iter().rev());
    let end = pairs.take_while(|(old, new)| old == new).count();
    let owned =
        |lines: &[&str]| lines[..lines.len() - end].iter().map(ToString::to_string).collect();
    Hunk { line: line + same, old: owned(old), new: owned(new) }
}

/// Aligns two lists of lines, and returns the pairs of ranges that correspond. Lines that differ
/// only in whitespace count as the same line.
fn line_parts(old: &[&str], new: &[&str]) -> Vec<(Range<usize>, Range<usize>)> {
    let mut parts = Vec::new();
    let (mut i, mut j) = (0, 0);
    let end = (old.len(), new.len());
    for (next_i, next_j) in matches(&letters(old), &letters(new)).into_iter().chain([end]) {
        if next_i - i == next_j - j && next_i - i > MOST_DIFFERENCES {
            parts.extend((i..next_i).zip(j..next_j).map(|(i, j)| (i..i + 1, j..j + 1)));
        } else {
            parts.push((i..next_i, j..next_j));
        }
        if (next_i, next_j) != end {
            parts.push((next_i..next_i + 1, next_j..next_j + 1));
        }
        (i, j) = (next_i + 1, next_j + 1);
    }
    parts
}

/// Returns a hash of each line that ignores whitespace.
fn letters(lines: &[&str]) -> Vec<u64> {
    let number = |line: &&str| {
        let mut hasher = DefaultHasher::new();
        line.split_whitespace().for_each(|part| hasher.write(part.as_bytes()));
        hasher.finish()
    };
    lines.iter().map(number).collect()
}

fn compare_words(mut start: usize, old: &str, new: &str, edits: &mut Vec<Edit>) {
    let (old, new) = (words(old), words(new));
    let (mut i, mut j) = (0, 0);
    let end = (old.len(), new.len());
    for (next_i, next_j) in matches(&old, &new).into_iter().chain([end]) {
        let after = start + length(&old[i..next_i]);
        if (i, j) != (next_i, next_j) {
            edits.push(Edit::new(start..after, new[j..next_j].concat()));
        }
        start = after + old.get(next_i).map_or(0, |word| word.chars().count());
        (i, j) = (next_i + 1, next_j + 1);
    }
}

fn length(parts: &[&str]) -> usize {
    parts.iter().map(|part| part.chars().count()).sum()
}

/// Splits a string into names, runs of spaces and tabs, and single other characters.
fn words(text: &str) -> Vec<&str> {
    let is_name = |character: char| character.is_alphanumeric() || character == '_';
    let is_space = |character| matches!(character, ' ' | '\t');
    let mut words = Vec::new();
    let mut rest = text;
    while let Some(first) = rest.chars().next() {
        let end = if is_name(first) {
            rest.find(|character| !is_name(character))
        } else if is_space(first) {
            rest.find(|character| !is_space(character))
        } else {
            Some(first.len_utf8())
        };
        let (word, after) = rest.split_at(end.unwrap_or(rest.len()));
        words.push(word);
        rest = after;
    }
    words
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn a_whole_new_text_becomes_its_differences() {
        let old = Text::from("fn a() {\nlet b=1;\n}\nlast\n");
        let new = "fn a() {\n    let b = 1;\n}\nlast\n";
        let whole = Change::new(vec![Edit::new(0..old.len(), new)]).unwrap();
        let smallest = smallest(&whole, &old, 0).unwrap();
        let edits = [Edit::new(9..9, "    "), Edit::new(14..14, " "), Edit::new(15..15, " ")];
        assert_eq!(smallest.edits(), edits);
    }

    #[test]
    fn a_hunk_has_whole_lines() {
        let text = Text::from("a\nb c\nd\ne\nf");
        let hunks = |edits: Vec<Edit>| {
            let found = hunks(&Change::new(edits).unwrap(), &text).unwrap();
            let hunk = |hunk: Hunk| (hunk.line, hunk.old.join("|"), hunk.new.join("|"));
            found.into_iter().map(hunk).collect::<Vec<_>>()
        };
        let hunk = |line, old: &str, new: &str| (line, old.to_owned(), new.to_owned());
        assert_eq!(hunks(vec![Edit::new(0..0, "x\ny\n")]), [hunk(0, "", "x|y")]);
        assert_eq!(hunks(vec![Edit::new(11..11, "\nx")]), [hunk(5, "", "x")]);
        assert_eq!(hunks(vec![Edit::new(6..8, "")]), [hunk(2, "d", "")]);
        // Two edits in one line are one hunk, and an edit in a later line is another.
        let edits = vec![Edit::new(2..3, "B"), Edit::new(4..5, "C"), Edit::new(8..9, "E")];
        assert_eq!(hunks(edits), [hunk(1, "b c", "B C"), hunk(3, "e", "E")]);
        assert_eq!(hunks(vec![Edit::new(0..11, "a\nb c\nD\ne\nf")]), [hunk(2, "d", "D")]);
        assert_eq!(hunks(vec![Edit::new(0..1, "a")]), []);
    }

    #[test]
    fn the_smallest_edits_give_the_same_text() {
        let old = "a b\nc d\ne\u{e9} f\n\n\ng(h, i)";
        for new in ["", "a b\n", "c d\na b\n", "g(\n    h,\n    i,\n)\n", "x\ny\ng(h, i)\n\n\n"] {
            let mut text = Text::from(old);
            let whole = Change::new(vec![Edit::new(0..text.len(), new)]).unwrap();
            smallest(&whole, &text, 0).unwrap().apply(&mut text).unwrap();
            assert_eq!(text.to_string(), new);
        }
    }

    proptest! {
        #[test]
        fn small_edits_give_the_same_text(
            old in "([ab] ?){0,3}(\n[ab ]{0,2}){0,80}",
            new in "([ab] ?){0,3}(\n[ab ]{0,2}){0,80}",
        ) {
            let mut text = Text::from(old.as_str());
            let whole = Change::new(vec![Edit::new(0..text.len(), new.as_str())]).unwrap();
            smallest(&whole, &text, 0).unwrap().apply(&mut text).unwrap();
            prop_assert_eq!(text.to_string(), new);
        }
    }

    #[test]
    fn a_change_outside_the_text_is_nothing() {
        let change = Change::new(vec![Edit::new(0..9, "")]).unwrap();
        assert_eq!(smallest(&change, &Text::from("short"), 0), None);
    }
}
