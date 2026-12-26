//! The work that a reference describes. Two references of the same work have the same key.

use std::collections::HashMap;

use unicode_normalization::UnicodeNormalization;

use crate::library::{Field, Reference, doi, family};

/// Letters that do not have a base letter and an accent, with their usual replacement.
const LETTERS: [(char, &str); 12] = [
    ('\u{df}', "ss"),
    ('\u{e6}', "ae"),
    ('\u{153}', "oe"),
    ('\u{f8}', "o"),
    ('\u{142}', "l"),
    ('\u{111}', "d"),
    ('\u{f0}', "d"),
    ('\u{fe}', "th"),
    ('\u{131}', "i"),
    ('\u{127}', "h"),
    ('\u{2be}', ""),
    ('\u{2bf}', ""),
];

/// Returns the letters and digits of a string in lowercase and without accents.
pub fn fold(text: &str) -> String {
    let letters =
        text.nfkd().flat_map(char::to_lowercase).filter(|letter| letter.is_alphanumeric());
    let mut folded = String::with_capacity(text.len());
    for letter in letters {
        match LETTERS.iter().find(|(own, _)| *own == letter) {
            Some((_, text)) => folded.push_str(text),
            None => folded.push(letter),
        }
    }
    folded
}

/// The marks of a work.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Work {
    pub doi: Option<String>,
    /// The first author, the year and the title in one form, or `None` without a title.
    pub name: Option<String>,
}

impl Work {
    pub fn of(reference: &Reference) -> Self {
        let title = reference.get(Field::Title);
        Self::new(reference.doi(), reference.first_author(), reference.year(), title)
    }

    /// Returns the work of an entry in a `.bib` file.
    pub fn of_entry(field: impl Fn(&str) -> Option<String>) -> Self {
        let address = field("doi").or_else(|| field("url").filter(|url| url.contains("doi.org/")));
        let authors = field("author").or_else(|| field("editor")).unwrap_or_default();
        let first = authors.split(" and ").next().unwrap_or_default();
        let first = match first.trim().strip_prefix('{').and_then(|name| name.strip_suffix('}')) {
            Some(group) => group,
            None => family(first),
        };
        let year = field("year").or_else(|| field("date")).unwrap_or_default();
        let year = year.split(|letter: char| !letter.is_ascii_digit()).find(|year| year.len() == 4);
        let title = field("title").unwrap_or_default();
        Self::new(address.and_then(|address| doi(&address)), first, year, &title)
    }

    fn new(doi: Option<String>, author: &str, year: Option<&str>, title: &str) -> Self {
        let title = fold(title);
        let author = fold(author);
        let name = format!("{author}|{}|{title}", year.unwrap_or_default());
        Self { doi, name: (!title.is_empty()).then_some(name) }
    }

    /// Whether both are the same work. Two different DOIs always are different works.
    pub fn is_same(&self, other: &Self) -> bool {
        match (&self.doi, &other.doi) {
            (Some(own), Some(other)) => own == other,
            _ => self.name.is_some() && self.name == other.name,
        }
    }
}

/// Works by their marks.
#[derive(Debug, Default)]
pub struct Index<'a> {
    works: Vec<&'a Work>,
    marks: HashMap<&'a str, Vec<usize>>,
}

impl<'a> Index<'a> {
    pub fn new(works: impl IntoIterator<Item = &'a Work>) -> Self {
        let mut index = Self::default();
        works.into_iter().for_each(|work| index.add(work));
        index
    }

    pub fn add(&mut self, work: &'a Work) {
        for mark in [&work.doi, &work.name].into_iter().flatten() {
            self.marks.entry(mark).or_default().push(self.works.len());
        }
        self.works.push(work);
    }

    /// Returns the index of the first equal work.
    pub fn find(&self, work: &Work) -> Option<usize> {
        let marks = [&work.doi, &work.name].into_iter().flatten();
        let places = marks.filter_map(|mark| self.marks.get(mark.as_str())).flatten();
        places.copied().filter(|place| self.works[*place].is_same(work)).min()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_lose_their_accents() {
        assert_eq!(
            fold("Stra\u{df}e, \u{c5}ngstr\u{f6}m & \u{141}\u{f3}d\u{17a} 2"),
            "strasseangstromlodz2"
        );
        assert_eq!(fold("e\u{301} \u{674e} \u{fb01}"), "e\u{674e}fi");
    }

    #[test]
    fn a_work_is_the_same_with_one_doi_or_one_name() {
        let work = |doi: &str, author, year, title| {
            Work::new((!doi.is_empty()).then(|| doi.to_owned()), author, Some(year), title)
        };
        let one = work("10.1/a", "Garcia", "2019", "The growth: a study");
        assert!(one.is_same(&work("10.1/a", "Other", "2020", "Another")));
        assert!(one.is_same(&work("", "GARCIA", "2019", "The Growth, a study.")));
        assert!(!one.is_same(&work("10.1/b", "Garcia", "2019", "The growth: a study")));
        assert!(!one.is_same(&work("", "Osei", "2019", "The growth: a study")));
        assert!(!work("", "", "2019", "").is_same(&work("", "", "2019", "")));
        let works = [work("", "Osei", "2019", "x"), one];
        let index = Index::new(&works);
        assert_eq!(index.find(&work("10.1/a", "", "", "")), Some(1));
        assert_eq!(index.find(&work("", "Osei", "2019", "X")), Some(0));
        assert_eq!(index.find(&work("", "Osei", "2020", "X")), None);
    }
}
