//! A library with the keys of its references, and the search in it.

use std::cell::OnceCell;

use text_editor_interface::text::plain_name;

use crate::check::{Duplicates, duplicates, missing};
use crate::key::{Used, keys};
use crate::library::{Field, Library, Reference};
use crate::work::fold;

/// A library that is ready for the lists.
#[derive(Debug)]
pub struct Collection {
    pub library: Library,
    /// The key of each reference.
    pub keys: Vec<String>,
    /// The words of each reference that a search finds.
    words: Vec<String>,
    /// All references in each [`Order`]. The lists need them again after each key.
    orders: [OnceCell<Vec<usize>>; 4],
    problems: OnceCell<Problems>,
}

/// The problems of a library.
#[derive(Debug, Default)]
pub struct Problems {
    pub duplicates: Vec<Duplicates>,
    /// The references without necessary fields, sorted by their authors.
    pub incomplete: Vec<(usize, Vec<Field>)>,
}

/// The column that a list is sorted by.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Order {
    #[default]
    Author,
    /// The newest year is first.
    Year,
    Title,
    Journal,
}

impl Order {
    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::Author => Self::Year,
            Self::Year => Self::Title,
            Self::Title => Self::Journal,
            Self::Journal => Self::Author,
        }
    }
}

/// Returns the text of a field as one line.
pub fn line(reference: &Reference, field: Field) -> String {
    plain_name(reference.get(field))
}

/// Returns the family names of the authors for a narrow column.
pub fn authors(reference: &Reference) -> String {
    let mut names = reference.authors();
    let first = plain_name(reference.first_author());
    match (names.nth(1), names.next()) {
        (None, _) => first,
        (Some(second), None) => format!("{first} & {}", plain_name(crate::library::family(second))),
        _ => format!("{first} et al."),
    }
}

/// Returns the words of a string in the form of a search.
fn words(text: &str) -> Vec<String> {
    text.split_whitespace().map(fold).filter(|word| !word.is_empty()).collect()
}

impl Collection {
    pub fn new(library: Library, used: &[Used]) -> Self {
        let keys = keys(&library.references, used);
        let words = library.references.iter().map(|reference| {
            let values =
                [Field::Author, Field::Title, Field::Journal].map(|own| reference.get(own));
            let values = format!("{} {}", values.join(" "), reference.year().unwrap_or_default());
            words(&values).join(" ")
        });
        let words = words.collect();
        Self { library, keys, words, orders: Default::default(), problems: OnceCell::new() }
    }

    /// Computes the keys again after a document has used a new one.
    pub fn use_keys(&mut self, used: &[Used]) {
        self.keys = keys(&self.library.references, used);
    }

    /// Returns the references that have all words of `text`, in this order.
    pub fn find(&self, text: &str, order: Order) -> Vec<usize> {
        let wanted = words(text);
        let has_all = |index: &usize| {
            let (words, key) = (&self.words[*index], fold(&self.keys[*index]));
            wanted.iter().all(|word| words.contains(word.as_str()) || key.contains(word.as_str()))
        };
        self.sorted(order).iter().copied().filter(has_all).collect()
    }

    fn sorted(&self, order: Order) -> &[usize] {
        self.orders[order as usize].get_or_init(|| {
            let mut all: Vec<usize> = (0..self.words.len()).collect();
            all.sort_by_cached_key(|index| {
                let reference = &self.library.references[*index];
                let author = fold(reference.first_author());
                let title = fold(reference.get(Field::Title));
                // A reference without the value is last.
                let last = |text: String| (text.is_empty(), text);
                let year = reference.year().and_then(|year| year.parse::<u16>().ok()).unwrap_or(0);
                let newest = u16::MAX - year;
                match order {
                    Order::Author => (last(author), newest, title),
                    Order::Year => ((false, String::new()), newest, author + &title),
                    Order::Title => (last(title), newest, author),
                    Order::Journal => (last(fold(reference.get(Field::Journal))), newest, author),
                }
            });
            all
        })
    }

    pub fn problems(&self) -> &Problems {
        self.problems.get_or_init(|| {
            let references = &self.library.references;
            let order = self.sorted(Order::Author).iter();
            let incomplete = order.map(|index| (*index, missing(&references[*index])));
            let incomplete = incomplete.filter(|(_, fields)| !fields.is_empty()).collect();
            Problems { duplicates: duplicates(references), incomplete }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn collection() -> Collection {
        let all = [
            ("Garcia, Ana\nM\u{fc}ller, J\u{f6}rg", "2019", "The growth of algae", "Rivers"),
            ("Osei, Kwame", "2021", "Dunes", ""),
            ("", "", "\u{c5}lesund: a map", "Atlas"),
            ("Garcia, Ana\nA, B\nC, D", "2020", "Algae and light", "Lakes"),
        ];
        let references = all.map(|(author, year, title, journal)| {
            let fields = [Field::Author, Field::Year, Field::Title, Field::Journal];
            let values: Vec<_> = fields.into_iter().zip([author, year, title, journal]).collect();
            Reference::new("", &values)
        });
        Collection::new(Library::new(references.into()), &[])
    }

    #[test]
    fn a_search_finds_all_words_in_any_field() {
        let own = collection();
        let find = |text| own.find(text, Order::Author);
        assert_eq!(find("garcia"), [3, 0]);
        assert_eq!(find("muller 2019"), [0]);
        assert_eq!(find("ALGAE lakes"), [3]);
        assert_eq!(find("alesund"), [2]);
        assert_eq!(find("osei2021dunes"), [1]);
        assert_eq!(find("garcia dunes"), Vec::<usize>::new());
        assert_eq!(find(" , "), [3, 0, 1, 2]);
    }

    #[test]
    fn each_order_puts_an_empty_value_last() {
        let own = collection();
        let mut order = Order::default();
        let mut next = || {
            let found = own.find("", order);
            order = order.next();
            found
        };
        assert_eq!(
            [next(), next(), next(), next()],
            [[3, 0, 1, 2], [1, 3, 0, 2], [2, 3, 1, 0], [2, 3, 0, 1]]
        );
        assert_eq!(order, Order::Author);
    }

    #[test]
    fn the_authors_fit_in_a_column() {
        let own = collection();
        let names: Vec<_> = own.library.references.iter().map(authors).collect();
        assert_eq!(names, ["Garcia & M\u{fc}ller", "Osei", "", "Garcia et al."]);
    }
}
