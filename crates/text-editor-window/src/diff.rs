use std::ops::Range;

use text_editor_text::{Change, Edit, Text};

/// The largest table for a comparison. Longer parts of a text change as a whole.
const MOST_CELLS: usize = 4_000_000;

/// The same change with the smallest edits, so that a cursor keeps its place in the text. A change
/// outside the text is nothing.
pub fn smallest(change: &Change, text: &Text) -> Option<Change> {
    if change.edits().last().is_some_and(|edit| edit.range.end > text.len()) {
        return None;
    }
    let mut edits = Vec::new();
    for edit in change.edits() {
        let old = text.slice(edit.range.clone());
        let old_lines: Vec<_> = old.split_inclusive('\n').collect();
        let new_lines: Vec<_> = edit.text.split_inclusive('\n').collect();
        for (old_part, new_part) in differences(&old_lines, &new_lines) {
            let start = edit.range.start + length(&old_lines[..old_part.start]);
            let (old, new) = (old_lines[old_part].concat(), new_lines[new_part].concat());
            let (old, new) = (words(&old), words(&new));
            edits.extend(differences(&old, &new).into_iter().map(|(old_part, new_part)| {
                let start = start + length(&old[..old_part.start]);
                Edit::new(start..start + length(&old[old_part]), new[new_part].concat())
            }));
        }
    }
    Change::new(edits).ok()
}

fn length(parts: &[&str]) -> usize {
    parts.iter().map(|part| part.chars().count()).sum()
}

/// Splits a text into names, spaces and single signs.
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

/// The parts of two lists that differ, from the longest list that both have in common.
fn differences<T: PartialEq>(old: &[T], new: &[T]) -> Vec<(Range<usize>, Range<usize>)> {
    let same = |(old, new): &(&T, &T)| old == new;
    let first = old.iter().zip(new).take_while(same).count();
    let (old, new) = (&old[first..], &new[first..]);
    let last = old.iter().rev().zip(new.iter().rev()).take_while(same).count();
    let (old, new) = (&old[..old.len() - last], &new[..new.len() - last]);
    if old.is_empty() && new.is_empty() {
        return Vec::new();
    }
    let width = new.len() + 1;
    if old.is_empty() || new.is_empty() || (old.len() + 1).saturating_mul(width) > MOST_CELLS {
        return vec![(first..first + old.len(), first..first + new.len())];
    }

    let mut common = vec![0_u32; (old.len() + 1) * width];
    for i in (0..old.len()).rev() {
        for j in (0..new.len()).rev() {
            common[i * width + j] = if old[i] == new[j] {
                common[(i + 1) * width + j + 1] + 1
            } else {
                common[(i + 1) * width + j].max(common[i * width + j + 1])
            };
        }
    }
    let (mut i, mut j) = (0, 0);
    let mut found: Vec<(Range<usize>, Range<usize>)> = Vec::new();
    while i < old.len() || j < new.len() {
        if i < old.len() && j < new.len() && old[i] == new[j] {
            (i, j) = (i + 1, j + 1);
            continue;
        }
        let (from_old, from_new) = (first + i, first + j);
        let skips_old = j == new.len()
            || i < old.len() && common[(i + 1) * width + j] >= common[i * width + j + 1];
        if skips_old {
            i += 1;
        } else {
            j += 1;
        }
        let (to_old, to_new) = (first + i, first + j);
        match found.last_mut() {
            Some((old, new)) if (old.end, new.end) == (from_old, from_new) => {
                (old.end, new.end) = (to_old, to_new);
            }
            _ => found.push((from_old..to_old, from_new..to_new)),
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_whole_new_text_becomes_its_differences() {
        let old = Text::from("fn a() {\nlet b=1;\n}\nlast\n");
        let new = "fn a() {\n    let b = 1;\n}\nlast\n";
        let whole = Change::new(vec![Edit::new(0..old.len(), new)]).unwrap();
        let smallest = smallest(&whole, &old).unwrap();
        let edits = [Edit::new(9..9, "    "), Edit::new(14..14, " "), Edit::new(15..15, " ")];
        assert_eq!(smallest.edits(), edits);
    }

    #[test]
    fn the_smallest_edits_give_the_same_text() {
        let old = "a b\nc d\ne\u{e9} f\n\n\ng(h, i)";
        for new in ["", "a b\n", "c d\na b\n", "g(\n    h,\n    i,\n)\n", "x\ny\ng(h, i)\n\n\n"] {
            let mut text = Text::from(old);
            let whole = Change::new(vec![Edit::new(0..text.len(), new)]).unwrap();
            smallest(&whole, &text).unwrap().apply(&mut text).unwrap();
            assert_eq!(text.to_string(), new);
        }
    }

    #[test]
    fn a_change_outside_the_text_is_nothing() {
        let change = Change::new(vec![Edit::new(0..9, "")]).unwrap();
        assert_eq!(smallest(&change, &Text::from("short")), None);
    }
}
