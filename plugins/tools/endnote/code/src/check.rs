//! The problems of a library: references of the same work, and references without necessary fields.

use std::collections::HashMap;

use crate::library::{Field, Reference};
use crate::work::fold;

/// The number of titles that one title is compared with. The titles are in alphabetical order.
const NEIGHBORS: usize = 30;
/// The maximum number of different letters in two titles of the same work.
const MOST_DIFFERENCES: usize = 4;
/// The minimum number of letters of a title before a colon to compare it alone.
const SHORTEST: usize = 12;

/// References that look like the same work.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Duplicates {
    /// The indexes of the references.
    pub references: Vec<usize>,
    /// Whether all of them have the same DOI. Else, only the titles and the year match.
    pub has_same_doi: bool,
}

/// Returns the groups of references that look like the same work, in the order of the library.
pub fn duplicates(references: &[Reference]) -> Vec<Duplicates> {
    let mut groups = Groups((0..references.len()).collect());
    let dois: Vec<_> = references.iter().map(Reference::doi).collect();
    let mut known = HashMap::new();
    for (place, doi) in dois.iter().enumerate() {
        if let Some(doi) = doi {
            groups.join(place, *known.entry(doi).or_insert(place));
        }
    }
    let titles: Vec<Title> = references.iter().map(Title::of).collect();
    let mut order: Vec<usize> =
        (0..titles.len()).filter(|own| !titles[*own].full.is_empty()).collect();
    // A small difference is near the start or near the end of a title, but rarely near both.
    for key in [Title::forward, Title::backward] {
        order.sort_by_cached_key(|place| key(&titles[*place]));
        for (index, one) in order.iter().enumerate() {
            for other in order[index + 1..].iter().take(NEIGHBORS) {
                let is_other_work =
                    matches!((&dois[*one], &dois[*other]), (Some(a), Some(b)) if a != b);
                if !is_other_work && titles[*one].is_close(&titles[*other]) {
                    groups.join(*one, *other);
                }
            }
        }
    }
    let mut members: HashMap<usize, Vec<usize>> = HashMap::new();
    for place in 0..references.len() {
        members.entry(groups.first(place)).or_default().push(place);
    }
    let mut found: Vec<_> = members.into_values().filter(|group| group.len() > 1).collect();
    found.sort_unstable();
    let group = |references: Vec<usize>| {
        let first = &dois[references[0]];
        let has_same_doi = first.is_some() && references.iter().all(|own| dois[*own] == *first);
        Duplicates { references, has_same_doi }
    };
    found.into_iter().map(group).collect()
}

/// The group of each reference. A value is an earlier reference of the group, or the reference itself.
struct Groups(Vec<usize>);

impl Groups {
    fn first(&mut self, place: usize) -> usize {
        let mut first = place;
        while self.0[first] != first {
            self.0[first] = self.0[self.0[first]];
            first = self.0[first];
        }
        first
    }

    fn join(&mut self, one: usize, other: usize) {
        let (one, other) = (self.first(one), self.first(other));
        self.0[one.max(other)] = one.min(other);
    }
}

/// The parts of a reference that two works rarely share.
struct Title {
    year: String,
    author: String,
    full: Vec<char>,
    /// The title before a colon, if it is long enough to describe the work.
    main: Option<String>,
}

impl Title {
    fn of(reference: &Reference) -> Self {
        let title = reference.get(Field::Title);
        // An article at the start is often missing.
        let is_article = |word: &str| ["the", "a", "an"].contains(&&*word.to_lowercase());
        let title =
            title.split_once(' ').filter(|(word, _)| is_article(word)).map_or(title, |own| own.1);
        let main = fold(title.split(':').next().unwrap_or_default());
        Self {
            year: reference.year().unwrap_or_default().to_owned(),
            author: fold(reference.first_author()),
            full: fold(title).chars().collect(),
            main: (main.chars().count() >= SHORTEST).then_some(main),
        }
    }

    fn forward(&self) -> (String, Vec<char>) {
        (self.year.clone(), self.full.clone())
    }

    fn backward(&self) -> (String, Vec<char>) {
        (self.year.clone(), self.full.iter().rev().copied().collect())
    }

    /// Whether the year is the same, and the titles have only small differences.
    fn is_close(&self, other: &Self) -> bool {
        if self.year != other.year {
            return false;
        }
        let has_same_author =
            self.author == other.author || self.author.is_empty() || other.author.is_empty();
        if has_same_author && self.main.is_some() && self.main == other.main {
            return true;
        }
        let digits = |title: &[char]| -> Vec<char> {
            title.iter().copied().filter(char::is_ascii_digit).collect()
        };
        // The parts of a series differ only in their number.
        let most = if has_same_author { self.full.len() / 14 } else { 0 };
        digits(&self.full) == digits(&other.full)
            && is_near(&self.full, &other.full, most.min(MOST_DIFFERENCES))
    }
}

/// Whether at most `most` letters have to change, appear or disappear between two titles.
fn is_near(one: &[char], other: &[char], most: usize) -> bool {
    if one.len().abs_diff(other.len()) > most {
        return false;
    }
    // Each row has the distances to the starts of `other`, and only those near the diagonal matter.
    let mut row: Vec<usize> = (0..=other.len()).collect();
    for (index, letter) in one.iter().enumerate() {
        let first = index.saturating_sub(most);
        let last = other.len().min(index + most + 1);
        let mut corner = row[first];
        row[first] = if first == 0 { index + 1 } else { most + 1 };
        let mut lowest = row[first];
        for place in first..last {
            let change = corner + usize::from(*letter != other[place]);
            corner = row[place + 1];
            let above = if place + 1 > index + most { most + 1 } else { corner + 1 };
            row[place + 1] = change.min(above).min(row[place] + 1);
            lowest = lowest.min(row[place + 1]);
        }
        if lowest > most {
            return false;
        }
    }
    row[other.len()] <= most
}

/// Returns the fields that a reference needs for its type and does not have. One of several fields can
/// be enough, and then the first one is in the result.
pub fn missing(reference: &Reference) -> Vec<Field> {
    use Field::{
        AccessDate, Author, Date, Doi, Editor, Journal, Pages, Publisher, Title, Url, Volume, Year,
    };
    let (author, title, year): (&[_], &[_], &[_]) = (&[Author], &[Title], &[Year, Date]);
    let needed: &[&[Field]] = match &*reference.kind {
        "Journal Article" => &[author, title, &[Journal], year, &[Volume, Doi], &[Pages, Doi]],
        "Electronic Article" => &[author, title, &[Journal], year, &[Doi, Url]],
        "Magazine Article" | "Newspaper Article" => &[title, &[Journal], year],
        "Book" | "Edited Book" | "Electronic Book" => {
            &[&[Author, Editor], title, year, &[Publisher]]
        }
        "Book Section" | "Electronic Book Section" => {
            &[author, title, &[Journal], year, &[Publisher], &[Pages]]
        }
        "Conference Paper" | "Conference Proceedings" => &[author, title, &[Journal], year],
        "Thesis" | "Report" => &[author, title, year, &[Publisher]],
        "Web Page" => &[&[Author, Publisher], title, &[Url], &[Year, Date, AccessDate]],
        _ => &[author, title, year],
    };
    let is_missing = |own: &&&[Field]| own.iter().all(|field| reference.get(*field).is_empty());
    needed.iter().filter(is_missing).filter_map(|own| own.first().copied()).collect()
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn reference(author: &str, year: &str, title: &str, doi: &str) -> Reference {
        let fields = [Field::Author, Field::Year, Field::Title, Field::Doi];
        let values = fields.into_iter().zip([author, year, title, doi]);
        Reference::new("Book", &values.collect::<Vec<_>>())
    }

    fn groups(all: &[(&str, &str, &str, &str)]) -> Vec<Vec<usize>> {
        let all: Vec<_> = all.iter().map(|own| reference(own.0, own.1, own.2, own.3)).collect();
        duplicates(&all).into_iter().map(|group| group.references).collect()
    }

    #[test]
    fn the_same_doi_is_the_same_work() {
        let all = [
            ("A", "2019", "x", "10.1/a"),
            ("B", "2020", "y", "10.1/b"),
            ("C", "", "z", "https://doi.org/10.1/A"),
        ]
        .map(|own| reference(own.0, own.1, own.2, own.3));
        assert_eq!(duplicates(&all), [Duplicates { references: vec![0, 2], has_same_doi: true }]);
    }

    #[test]
    fn small_differences_of_a_title_do_not_count() {
        let title = "The growth of river algae in the north";
        for other in [
            "the growth of River-Algae in the North.",
            "Growth of river algae in the north",
            "The growth of river algea in the north",
            "The growth of river algae in the north: a study",
            "The grwth of river algae in the north",
        ] {
            let all = [("Garcia, A.", "2019", title, ""), ("Garcia, Ana", "2019", other, "10.1/a")];
            assert_eq!(groups(&all), [[0, 1]], "{other}");
        }
    }

    #[test]
    fn different_works_stay_apart() {
        let none = Vec::<Vec<usize>>::new();
        let title = "The growth of river algae in the north";
        for (author, year, other, doi) in [
            ("Garcia", "2020", title, ""),
            ("Garcia", "2019", "The growth of river reeds in the north", ""),
            ("Garcia", "2019", title, "10.1/b"),
            ("Osei", "2019", "The growth of river algea in the north", ""),
        ] {
            let all = [("Garcia", "2019", title, "10.1/a"), (author, year, other, doi)];
            assert_eq!(groups(&all), none, "{other}");
        }
        let parts = [
            ("A", "2001", "Handbook of the ice, part 1", ""),
            ("A", "2001", "Handbook of the ice, part 2", ""),
        ];
        assert_eq!(groups(&parts), none);
        assert_eq!(groups(&[("A", "2001", "", ""), ("A", "2001", "", "")]), none);
    }

    #[test]
    fn a_library_with_many_references_is_compared_quickly() {
        let all: Vec<_> = (0..6_000)
            .map(|index| {
                reference(
                    "Garcia",
                    "2019",
                    &format!("The growth of algae number {}", index / 2),
                    "",
                )
            })
            .collect();
        assert_eq!(duplicates(&all).len(), 3_000);
    }

    #[test]
    fn each_type_needs_its_fields() {
        use Field::{
            Author, Date, Doi, Editor, Journal, Pages, Publisher, Title, Url, Volume, Year,
        };
        let without = |kind: &str, fields: &[Field]| {
            let values: Vec<_> = fields.iter().map(|field| (*field, "x")).collect();
            missing(&Reference::new(kind, &values))
        };
        assert_eq!(without("Journal Article", &[Author, Title, Year]), [Journal, Volume, Pages]);
        assert_eq!(without("Journal Article", &[Author, Title, Date, Journal, Doi]), []);
        assert_eq!(without("Book", &[Editor, Title, Year]), [Publisher]);
        assert_eq!(without("Web Page", &[Publisher, Title]), [Url, Year]);
        assert_eq!(without("Type 77", &[]), [Author, Title, Year]);
    }

    /// The distance of two texts without a limit.
    fn distance(one: &[char], other: &[char]) -> usize {
        match (one.split_first(), other.split_first()) {
            (None, _) => other.len(),
            (_, None) => one.len(),
            (Some((a, one_rest)), Some((b, other_rest))) if a == b => {
                distance(one_rest, other_rest)
            }
            (Some((_, one_rest)), Some((_, other_rest))) => {
                1 + distance(one_rest, other_rest)
                    .min(distance(one_rest, other))
                    .min(distance(one, other_rest))
            }
        }
    }

    proptest! {
        #[test]
        fn the_quick_distance_is_right(one in "[ab]{0,7}", other in "[abc]{0,7}", most in 0..5_usize) {
            let [one, other]: [Vec<char>; 2] = [one, other].map(|text| text.chars().collect());
            prop_assert_eq!(is_near(&one, &other, most), distance(&one, &other) <= most);
        }
    }
}
