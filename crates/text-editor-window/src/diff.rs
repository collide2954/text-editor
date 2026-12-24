use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Range;

use text_editor_text::{Change, Edit, Text};

/// The most differences that one search finds. Its time grows with their square.
const MOST_DIFFERENCES: usize = 50;
/// How many changed parts before and after the cursor are compared word by word.
const DETAILED: usize = 100;
/// The most bytes of a part that is compared word by word.
const LONGEST: usize = 20_000;

/// The same change with small edits, so that a cursor keeps its place in the text. Far from the
/// cursor, an edit replaces full lines. A change outside the text is nothing.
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

/// Splits two lists of lines into parts that belong together. A line of which only the spaces
/// changed is still the same line.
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

/// A number for each line that does not depend on its spaces.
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

/// The places of the items that two lists have in common, in the order of both. Lists with many
/// differences are split at the items that each has once.
fn matches<T: Copy + Eq + Hash>(old: &[T], new: &[T]) -> Vec<(usize, usize)> {
    let first = old.iter().zip(new).take_while(|(old, new)| old == new).count();
    let ends = old[first..].iter().rev().zip(new[first..].iter().rev());
    let last = ends.take_while(|(old, new)| old == new).count();
    let end = (old.len() - last, new.len() - last);
    let (old, new) = (&old[first..end.0], &new[first..end.1]);

    let middle = shortest(old, new).unwrap_or_else(|| {
        let mut found = Vec::new();
        let (mut i, mut j) = (0, 0);
        let end = (old.len(), new.len());
        for (next_i, next_j) in anchors(old, new).into_iter().chain([end]) {
            let between = shortest(&old[i..next_i], &new[j..next_j]).unwrap_or_default();
            found.extend(between.into_iter().map(|(a, b)| (i + a, j + b)));
            if (next_i, next_j) != end {
                found.push((next_i, next_j));
            }
            (i, j) = (next_i + 1, next_j + 1);
        }
        found
    });
    let middle = middle.into_iter().map(|(i, j)| (first + i, first + j));
    let start = (0..first).map(|place| (place, place));
    start.chain(middle).chain((0..last).map(|place| (end.0 + place, end.1 + place))).collect()
}

/// The items that each list has once, without those that changed their order.
fn anchors<T: Copy + Eq + Hash>(old: &[T], new: &[T]) -> Vec<(usize, usize)> {
    let once = |list: &[T]| {
        let mut places = HashMap::new();
        for (place, item) in list.iter().enumerate() {
            places.entry(*item).and_modify(|place| *place = None).or_insert(Some(place));
        }
        places
    };
    let (old_places, new_places) = (once(old), once(new));
    let place = |places: &HashMap<T, Option<usize>>, item| places.get(item).copied().flatten();
    let both =
        old.iter().filter_map(|item| Some((place(&old_places, item)?, place(&new_places, item)?)));
    let both: Vec<_> = both.collect();

    // For each length, the chain in the order of both that ends first in the new list.
    let mut ends: Vec<usize> = Vec::new();
    let mut before = Vec::with_capacity(both.len());
    for (index, (_, j)) in both.iter().enumerate() {
        let length = ends.partition_point(|end| both[*end].1 < *j);
        before.push(length.checked_sub(1).map(|shorter| ends[shorter]));
        if let Some(end) = ends.get_mut(length) {
            *end = index;
        } else {
            ends.push(index);
        }
    }
    let chain = std::iter::successors(ends.last().copied(), |index| before[*index]);
    let mut chain: Vec<_> = chain.map(|index| both[index]).collect();
    chain.reverse();
    chain
}

/// The longest list that two lists have in common, if they have few differences, after Myers.
/// Each round allows one more difference and goes as far as it can on each diagonal.
fn shortest<T: Eq>(old: &[T], new: &[T]) -> Option<Vec<(usize, usize)>> {
    let most = MOST_DIFFERENCES.min(old.len() + new.len());
    let middle = most + 1;
    // How far each diagonal goes in the old list.
    let mut far = vec![0; 2 * middle + 1];
    let mut rounds = Vec::new();
    for round in 0..=most {
        rounds.push(far.clone());
        for diagonal in (middle - round..=middle + round).step_by(2) {
            let (mut i, _) = step(&far, diagonal, middle, round);
            let mut j = i + middle - diagonal;
            while i < old.len() && j < new.len() && old[i] == new[j] {
                (i, j) = (i + 1, j + 1);
            }
            far[diagonal] = i;
            if (i, j) == (old.len(), new.len()) {
                return Some(way_back(&rounds, middle, (i, j)));
            }
        }
    }
    None
}

/// Where a round starts on a diagonal, and whether it comes there with an item of the new list.
fn step(far: &[usize], diagonal: usize, middle: usize, round: usize) -> (usize, bool) {
    let (before, after) = (far[diagonal - 1], far[diagonal + 1]);
    let is_new = diagonal == middle - round || diagonal != middle + round && before < after;
    (if is_new { after } else { before + 1 }, is_new)
}

fn way_back(rounds: &[Vec<usize>], middle: usize, end: (usize, usize)) -> Vec<(usize, usize)> {
    let mut found = Vec::new();
    let (mut i, mut j) = end;
    for (round, far) in rounds.iter().enumerate().rev() {
        let (start, is_new) = step(far, i + middle - j, middle, round);
        while i > start {
            (i, j) = (i - 1, j - 1);
            found.push((i, j));
        }
        if round > 0 {
            (i, j) = if is_new { (i, j - 1) } else { (i - 1, j) };
        }
    }
    found.reverse();
    found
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

        #[test]
        fn few_differences_are_as_few_as_possible(old in "[abc]{0,9}", new in "[abc]{0,9}") {
            let (old, new): (Vec<_>, Vec<_>) = (old.chars().collect(), new.chars().collect());
            let mut common = vec![vec![0; new.len() + 1]; old.len() + 1];
            for (i, j) in (0..old.len()).flat_map(|i| (0..new.len()).map(move |j| (i, j))) {
                common[i + 1][j + 1] = if old[i] == new[j] {
                    common[i][j] + 1
                } else {
                    common[i][j + 1].max(common[i + 1][j])
                };
            }
            let found = matches(&old, &new);
            prop_assert_eq!(found.len(), common[old.len()][new.len()]);
            prop_assert!(found.iter().all(|(i, j)| old[*i] == new[*j]));
            prop_assert!(found.windows(2).all(|two| two[0].0 < two[1].0 && two[0].1 < two[1].1));
        }
    }

    #[test]
    fn many_differences_are_split_at_the_lines_that_each_text_has_once() {
        let old: Vec<_> = (0..500).collect();
        let new: Vec<_> = (0..500).map(|n| if n % 5 == 0 { 9 } else { n }).collect();
        assert_eq!(matches(&old, &new).len(), 400);
    }

    #[test]
    fn a_change_outside_the_text_is_nothing() {
        let change = Change::new(vec![Edit::new(0..9, "")]).unwrap();
        assert_eq!(smallest(&change, &Text::from("short"), 0), None);
    }
}
