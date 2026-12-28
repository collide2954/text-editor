//! The match of some typed letters with the path of a file.

use std::num::NonZero;
use std::thread;

/// The fewest paths for one thread. With less work, the start of a thread takes longer than the match.
const PART: usize = 4000;
/// The points for each letter that matches.
const LETTER: i32 = 16;
/// More points for a letter at the start of a name in the path, or at the start of a word in it.
const START_OF_NAME: i32 = 10;
const START_OF_WORD: i32 = 8;
/// More points for a letter directly after the last one that matches.
const NEXT: i32 = 6;
/// More points for a letter in the name of the file, and not in its folder.
const IN_FILE_NAME: i32 = 4;
/// The points that a gap between two letters costs, and the most that a long one costs.
const GAP: i32 = 3;
const LONGEST_GAP: i32 = 12;
/// The points of a place that cannot match. A few more or fewer points do not change that.
const NONE: i32 = i32::MIN / 2;

/// The typed words, for the match with many paths.
#[derive(Debug)]
struct Matcher {
    words: Vec<Vec<char>>,
    /// The letters of the present path.
    letters: Vec<Letter>,
    /// For each letter of the path, the points of a match of the word that ends there.
    points: Vec<i32>,
}

#[derive(Clone, Copy, Debug)]
struct Letter {
    own: char,
    /// The same letter in lowercase.
    small: char,
    /// The points for its place in the path.
    points: i32,
    /// Whether it is in the name of the file.
    is_in_name: bool,
}

impl Matcher {
    /// Reads the typed words, which spaces separate.
    fn new(input: &str) -> Self {
        let words = input.split_whitespace().map(|word| word.chars().collect()).collect();
        Self { words, letters: Vec::new(), points: Vec::new() }
    }

    /// Returns how well a path fits, with more points for a better match. It fits if it has the letters of
    /// each word in their order. An uppercase letter fits only itself.
    fn score(&mut self, path: &str) -> Option<i32> {
        if !self.words.iter().all(|word| has_letters(path, word)) {
            return None;
        }
        self.read(path);
        let words = self.words.iter();
        Some(words.map(|word| points(word, &self.letters, &mut self.points)).sum())
    }

    fn read(&mut self, path: &str) {
        let name = path.rfind('/').map_or(0, |at| at + 1);
        self.letters.clear();
        let mut last = '/';
        for (at, own) in path.char_indices() {
            let is_start = !last.is_alphanumeric()
                || last.is_lowercase() && own.is_uppercase()
                || last.is_numeric() != own.is_numeric();
            let points = match (last, is_start && own.is_alphanumeric()) {
                ('/', _) => START_OF_NAME,
                (_, true) => START_OF_WORD,
                _ => 0,
            };
            self.letters.push(Letter { own, small: small(own), points, is_in_name: at >= name });
            last = own;
        }
    }
}

/// Returns a letter in lowercase.
fn small(letter: char) -> char {
    if letter.is_ascii() {
        letter.to_ascii_lowercase()
    } else {
        letter.to_lowercase().next().unwrap_or(letter)
    }
}

/// Whether a path has the letters of a word in their order.
fn has_letters(path: &str, word: &[char]) -> bool {
    let mut letters = path.chars();
    word.iter().all(|wanted| letters.any(|own| own == *wanted || small(own) == *wanted))
}

/// Returns the points of the best match of a word with a path that has its letters.
fn points(word: &[char], letters: &[Letter], points: &mut Vec<i32>) -> i32 {
    let Some((first, rest)) = word.split_first() else { return 0 };
    let fits = |letter: &Letter, wanted: char| letter.own == wanted || letter.small == wanted;
    let own = |letter: &Letter, wanted: char| {
        fits(letter, wanted).then_some(LETTER + if letter.is_in_name { IN_FILE_NAME } else { 0 })
    };
    let start = letters.iter().position(|letter| fits(letter, *first)).unwrap_or(letters.len());
    let letters = &letters[start..];
    points.clear();
    points.extend(
        letters.iter().map(|letter| own(letter, *first).map_or(NONE, |own| own + letter.points)),
    );
    for wanted in rest {
        // The points of the letters before this one. The last of them can be directly before it, or
        // somewhere before it, with the cost of the gap.
        let (mut next, mut after_gap, mut best) = (NONE, NONE, NONE);
        for (letter, points) in letters.iter().zip(points.iter_mut()) {
            let last = *points;
            *points = own(letter, *wanted).map_or(NONE, |own| {
                let after = (after_gap - GAP).max(best - LONGEST_GAP) + letter.points;
                own + after.max(next + NEXT.max(letter.points))
            });
            (next, after_gap, best) = (last, (after_gap - 1).max(last), best.max(last));
        }
    }
    points.iter().copied().max().unwrap_or_default()
}

/// Returns the paths that fit an input, by their indexes in the list, with their points. `wanted` has
/// the indexes to look at.
pub fn matches(input: &str, paths: &[String], wanted: &[usize]) -> Vec<(usize, i32)> {
    let find = |wanted: &[usize]| {
        let mut matcher = Matcher::new(input);
        let own = |index: &usize| Some((*index, matcher.score(&paths[*index])?));
        wanted.iter().filter_map(own).collect::<Vec<_>>()
    };
    let threads = thread::available_parallelism().map_or(1, NonZero::get);
    let part = wanted.len().div_ceil(threads).max(PART);
    if wanted.len() <= part {
        return find(wanted);
    }
    thread::scope(|scope| {
        let parts: Vec<_> =
            wanted.chunks(part).map(|wanted| scope.spawn(move || find(wanted))).collect();
        parts.into_iter().flat_map(|part| part.join().unwrap_or_default()).collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The paths that fit, with the best one first.
    fn found<'a>(input: &str, paths: &[&'a str]) -> Vec<&'a str> {
        let mut matcher = Matcher::new(input);
        let mut found: Vec<_> =
            paths.iter().filter_map(|path| Some((matcher.score(path)?, *path))).collect();
        found.sort_by_key(|(score, _)| -score);
        found.into_iter().map(|(_, path)| path).collect()
    }

    #[test]
    fn letters_fit_in_their_order() {
        let paths = ["src/main.rs", "src/lib.rs"];
        assert_eq!(found("smr", &paths), ["src/main.rs"]);
        assert_eq!(found("rsm", &paths), [""; 0]);
        assert_eq!(found("", &paths), paths);
        assert_eq!(found("mainrsx", &paths), [""; 0]);
    }

    #[test]
    fn a_name_is_better_than_a_folder() {
        let paths = ["editor/src/main.rs", "tests/editor.rs", "docs/red/tour.md"];
        assert_eq!(found("editor", &paths), ["tests/editor.rs", "editor/src/main.rs"]);
        assert_eq!(found("edtour", &paths), ["docs/red/tour.md"]);
    }

    #[test]
    fn the_starts_of_words_are_better_than_letters_inside() {
        let paths = ["src/snapshot.rs", "src/split_pane.rs", "src/SplitPane.rs"];
        let best = found("sp", &paths);
        assert_eq!(best.last(), Some(&"src/snapshot.rs"), "{best:?}");
        assert_eq!(found("plugin", &["a/pxlugin.rs", "a/plugin.rs"])[0], "a/plugin.rs");
    }

    #[test]
    fn each_word_fits_by_itself() {
        let paths = ["window/src/editor.rs", "host/src/editor.rs", "window/src/main.rs"];
        assert_eq!(found("editor win", &paths), ["window/src/editor.rs"]);
        assert_eq!(found("win/ed", &paths), ["window/src/editor.rs"]);
    }

    #[test]
    fn a_capital_fits_only_itself() {
        let paths = ["README.md", "docs/readme.txt"];
        assert_eq!(found("README", &paths), ["README.md"]);
        assert_eq!(found("readme", &paths).len(), 2);
        assert_eq!(found("ärger", &["Ärger.txt"]), ["Ärger.txt"]);
    }

    /// A letter far away from the others is not the reason to prefer a path without the word.
    #[test]
    fn a_long_gap_costs_only_a_part() {
        let long = "window/a/very/long/way/to/the/lib.rs";
        assert!(Matcher::new("wlib").score(long) > Matcher::new("wlib").score("we/plaxixbx.rs"));
    }
}
