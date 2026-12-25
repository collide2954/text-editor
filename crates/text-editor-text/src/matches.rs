use std::collections::HashMap;
use std::hash::Hash;

/// Maximum number of differences in one search. The run time grows with its square.
pub const MOST_DIFFERENCES: usize = 50;

/// Returns the index pairs of the items that two lists have in common, in ascending order. With
/// more than `MOST_DIFFERENCES` differences, the lists are split at the items that occur once in
/// each, as in a patience diff, and the result can be incomplete.
pub fn matches<T: Copy + Eq + Hash>(old: &[T], new: &[T]) -> Vec<(usize, usize)> {
    between_ends(old, new, |old, new| shortest(old, new).unwrap_or_else(|| split(old, new)))
}

/// Matches the common prefix and the common suffix of two lists, and calls `search` for the items
/// between them.
fn between_ends<T: Eq>(
    old: &[T],
    new: &[T],
    search: impl Fn(&[T], &[T]) -> Vec<(usize, usize)>,
) -> Vec<(usize, usize)> {
    let first = old.iter().zip(new).take_while(|(old, new)| old == new).count();
    let ends = old[first..].iter().rev().zip(new[first..].iter().rev());
    let last = ends.take_while(|(old, new)| old == new).count();
    let end = (old.len() - last, new.len() - last);
    let middle = search(&old[first..end.0], &new[first..end.1]);
    let middle = middle.into_iter().map(|(i, j)| (first + i, first + j));
    let start = (0..first).map(|place| (place, place));
    start.chain(middle).chain((0..last).map(|place| (end.0 + place, end.1 + place))).collect()
}

/// Splits two lists at their anchors and searches each part.
fn split<T: Copy + Eq + Hash>(old: &[T], new: &[T]) -> Vec<(usize, usize)> {
    let mut found = Vec::new();
    let (mut i, mut j) = (0, 0);
    let end = (old.len(), new.len());
    for (next_i, next_j) in anchors(old, new).into_iter().chain([end]) {
        let search = |old: &[T], new: &[T]| shortest(old, new).unwrap_or_default();
        let between = between_ends(&old[i..next_i], &new[j..next_j], search);
        found.extend(between.into_iter().map(|(a, b)| (i + a, j + b)));
        if (next_i, next_j) != end {
            found.push((next_i, next_j));
        }
        (i, j) = (next_i + 1, next_j + 1);
    }
    found
}

/// Returns the index pairs of the items that occur once in each list. If their order differs, only
/// the longest increasing subsequence is kept.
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

    // For each length, the end of the increasing subsequence that ends earliest in the new list.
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

/// Finds the longest common subsequence of two lists with the Myers algorithm. Returns `None` if
/// they have more than `MOST_DIFFERENCES` differences. Each round allows one more difference and
/// extends each diagonal as far as possible.
fn shortest<T: Eq>(old: &[T], new: &[T]) -> Option<Vec<(usize, usize)>> {
    let most = MOST_DIFFERENCES.min(old.len() + new.len());
    let middle = most + 1;
    // The furthest index in the old list on each diagonal.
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

/// Returns the index in the old list where a round starts on a diagonal, and whether the step to it
/// is an insertion.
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

    proptest! {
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
}
