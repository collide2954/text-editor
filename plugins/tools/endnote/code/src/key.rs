//! The keys of the citations, such as `garcia2019growth`.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::library::{Field, Reference};
use crate::work::{Index, Work, fold};

/// Words at the start of a title that do not describe it.
const SMALL: [&str; 32] = [
    "a", "an", "and", "are", "at", "das", "de", "der", "des", "die", "do", "does", "ein", "eine",
    "el", "for", "from", "how", "in", "is", "la", "las", "le", "les", "los", "of", "on", "the",
    "to", "un", "une", "what",
];
/// The maximum number of characters of a key from a label.
const LONGEST: usize = 64;

/// A key that a document has. The number of the reference is not a part of it, because EndNote can
/// change it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Used {
    pub key: String,
    pub doi: Option<String>,
    pub name: Option<String>,
}

impl Used {
    pub fn new(key: &str, reference: &Reference) -> Self {
        let Work { doi, name } = Work::of(reference);
        Self { key: key.to_owned(), doi, name }
    }
}

/// Returns the key of each reference. All references of one work have the same key. It comes from the
/// label if this is a key, then from `used`, and else from the first author, the year and a word of the
/// title. A letter follows if another work has the same key.
pub fn keys(references: &[Reference], used: &[Used]) -> Vec<String> {
    let works: Vec<Work> = references.iter().map(Work::of).collect();
    let index = Index::new(&works);
    // The first reference of each work.
    let first = |place: usize| index.find(&works[place]).unwrap_or(place);
    let firsts: Vec<usize> = (0..works.len()).map(first).collect();
    let mut keys: Vec<Option<String>> = vec![None; works.len()];
    let mut taken = HashSet::new();
    for (reference, first) in references.iter().zip(&firsts) {
        let label = reference.get(Field::Label);
        if keys[*first].is_none() && is_key(label) && taken.insert(label.to_lowercase()) {
            keys[*first] = Some(label.to_owned());
        }
    }
    for own in used {
        let work = Work { doi: own.doi.clone(), name: own.name.clone() };
        let first = index.find(&work).map(|place| firsts[place]);
        // The key stays reserved if the reference is gone.
        if taken.insert(own.key.to_lowercase())
            && let Some(key) = first.and_then(|first| keys.get_mut(first))
        {
            key.get_or_insert_with(|| own.key.clone());
        }
    }
    for (place, first) in firsts.iter().enumerate() {
        if keys[*first].is_none() {
            let base = made(&references[place]);
            let mut candidates = (0_u32..).map(|count| format!("{base}{}", letters(count)));
            keys[*first] = candidates.find(|key| taken.insert(key.clone()));
        }
    }
    firsts.iter().map(|first| keys[*first].clone().unwrap_or_default()).collect()
}

/// Whether a label is a key for Pandoc and for BibTeX.
fn is_key(label: &str) -> bool {
    let is_letter = |letter: char| letter.is_alphanumeric() || letter == '_';
    label.starts_with(is_letter)
        && label.ends_with(is_letter)
        && label.chars().count() <= LONGEST
        && label.chars().all(|letter| is_letter(letter) || ":.-+/".contains(letter))
        // Two marks in a row end a key in Pandoc.
        && !label.as_bytes().windows(2).any(|pair| pair.iter().all(u8::is_ascii_punctuation))
}

fn made(reference: &Reference) -> String {
    let words = reference.get(Field::Title).split(|letter: char| {
        letter.is_whitespace() || matches!(letter, '-' | '/' | '\u{2013}' | '\u{2014}' | ':')
    });
    let mut words = words.map(fold).filter(|word| !word.is_empty());
    let first = words.next().unwrap_or_default();
    let is_small = |word: &str| SMALL.contains(&word);
    let word = if is_small(&first) { words.find(|word| !is_small(word)) } else { None };
    let word = word.unwrap_or(first);
    let word: String = word.chars().take(20).collect();
    let author: String = fold(reference.first_author()).chars().take(30).collect();
    let key = format!("{author}{}{word}", reference.year().unwrap_or_default());
    if key.is_empty() { "reference".into() } else { key }
}

/// Returns nothing for 0, and then `b` to `z`, `ba`, `bb` and so on.
fn letters(mut count: u32) -> String {
    let mut letters = Vec::new();
    while count > 0 {
        letters.push(char::from(b'a' + u8::try_from(count % 26).unwrap_or(0)));
        count /= 26;
    }
    letters.iter().rev().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reference(author: &str, year: &str, title: &str, label: &str) -> Reference {
        let values = [
            (Field::Author, author),
            (Field::Year, year),
            (Field::Title, title),
            (Field::Label, label),
        ];
        Reference::new("", &values)
    }

    #[test]
    fn a_key_has_the_author_the_year_and_a_word() {
        for (author, year, title, key) in [
            ("Garcia, Ana", "2019", "The growth of river algae", "garcia2019growth"),
            ("M\u{fc}ller-L\u{f6}w, J.", "2001", "On the: Why?", "mullerlow2001why"),
            ("van der Berg, Jan", "", "DNA-based tests", "vanderbergdna"),
            ("\u{674e}, \u{56db}", "2020", "\u{6cb3} b", "\u{674e}2020\u{6cb3}"),
            ("", "1999", "The", "1999the"),
            ("", "", "", "reference"),
        ] {
            assert_eq!(keys(&[reference(author, year, title, "")], &[]), [key]);
        }
    }

    #[test]
    fn a_label_is_the_key_if_it_can_be_one() {
        let key = |label: &str| keys(&[reference("Osei", "2011", "Dunes", label)], &[]).remove(0);
        for label in ["Osei2011", "osei:dunes-1", "a_b.c"] {
            assert_eq!(key(label), label);
        }
        for label in ["two words", "a,b", "{a}", "a--b", "-a", "a:", "@a", ""] {
            assert_eq!(key(label), "osei2011dunes");
        }
        // The second work with the same label gets its own key.
        let both = [reference("A", "1", "x", "same"), reference("B", "2000", "y", "Same")];
        assert_eq!(keys(&both, &[]), ["same", "b2000y"]);
    }

    #[test]
    fn different_works_have_different_keys() {
        let titles = ["The growth of algae", "Growth of reeds", "The Growth of Algae.", "Growth"];
        let mut all: Vec<_> =
            titles.iter().map(|title| reference("Garcia, A.", "2019", title, "")).collect();
        all.push(reference("Garcia, B.", "2019", "The growth", "garcia2019growthb"));
        let expected = [
            "garcia2019growth",
            "garcia2019growthc",
            "garcia2019growth",
            "garcia2019growthd",
            "garcia2019growthb",
        ];
        assert_eq!(keys(&all, &[]), expected);
        assert_eq!([0, 1, 25, 26, 27].map(letters), ["", "b", "z", "ba", "bb"]);
    }

    #[test]
    fn a_used_key_stays_after_a_change_of_the_library() {
        let [one, two] = ["Growth of algae", "Growth of reeds"]
            .map(|title| reference("Garcia", "2019", title, ""));
        let all = [one.clone(), two.clone()];
        let used = [Used::new(&keys(&all, &[])[1], &two)];
        assert_eq!(used[0].key, "garcia2019growthb");
        assert_eq!(keys(std::slice::from_ref(&two), &used), ["garcia2019growthb"]);
        assert_eq!(keys(&[two, one.clone()], &used), ["garcia2019growthb", "garcia2019growth"]);
        // No other work gets the key of a reference that is gone.
        let used = [Used::new("garcia2019growth", &one)];
        let other = reference("Garcia", "2019", "Growth of trees", "");
        assert_eq!(keys(&[other], &used), ["garcia2019growthb"]);
    }
}
