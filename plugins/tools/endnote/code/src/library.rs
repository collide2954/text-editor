//! The references of a library, from its database or from a file that EndNote has exported.

mod database;
mod export;
mod field;
mod find;

pub use field::Field;
pub use find::{Format, Found, find};

use std::collections::BTreeMap;

use text_editor_interface::path;

use crate::Files;
use crate::sqlite::{self, Fault};

/// The maximum number of references.
const MOST_REFERENCES: usize = 200_000;
/// The maximum size of all texts of a library in bytes.
const LARGEST_LIBRARY: usize = 256 * 1024 * 1024;
/// The maximum number of characters of a value.
const LONGEST_VALUE: usize = 100_000;
/// The number of attempts to read a library while EndNote writes to it.
const ATTEMPTS: usize = 3;

/// The content of a library.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Library {
    pub name: String,
    pub references: Vec<Reference>,
    /// The folder with the attached files.
    pub attachments: Option<String>,
    /// A note about the content for the user, such as missing changes.
    pub note: Option<String>,
    /// The parts of the files that change when EndNote writes, or nothing if it was writing.
    stamp: Vec<Vec<u8>>,
}

/// A reference of a library.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Reference {
    /// The number of the record. EndNote can change it when it copies a library.
    pub number: String,
    /// The type in the words of EndNote, such as `Journal Article`.
    pub kind: String,
    values: BTreeMap<Field, String>,
    /// The attached files, each as the names of its folders and its file.
    pub files: Vec<Vec<String>>,
}

impl Library {
    /// Creates a library without files.
    pub fn new(references: Vec<Reference>) -> Self {
        Self { references, ..Self::default() }
    }
}

impl Reference {
    /// Creates a reference with a type and some values.
    pub fn new(kind: &str, values: &[(Field, &str)]) -> Self {
        let mut reference = Self { kind: kind.to_owned(), ..Self::default() };
        for (field, value) in values {
            reference.add(*field, value);
        }
        reference
    }

    /// Returns a value, or an empty text. Several persons or keywords have a line each.
    pub fn get(&self, field: Field) -> &str {
        self.values.get(&field).map_or("", String::as_str)
    }

    /// Returns all values in the order of [`Field`].
    pub fn values(&self) -> impl Iterator<Item = (Field, &str)> {
        self.values.iter().map(|(field, value)| (*field, value.as_str()))
    }

    /// Adds a value after the earlier ones of the field.
    pub fn add(&mut self, field: Field, value: &str) {
        let value = clean(value);
        if value.is_empty() {
            return;
        }
        let own = self.values.entry(field).or_default();
        if !own.is_empty() {
            own.push('\n');
        }
        own.push_str(&value);
    }

    /// Adds an attached file. A path that leads out of the folder with the attached files is ignored.
    fn attach(&mut self, file: &str) {
        let file = file.trim();
        let file = file.strip_prefix("internal-pdf://").unwrap_or(file);
        let names: Vec<_> = file.split(['/', '\\']).filter(|name| !name.is_empty()).collect();
        let is_safe = |name: &&str| *name != "." && *name != ".." && !name.contains([':', '\0']);
        if !names.is_empty() && !file.starts_with(['/', '\\']) && names.iter().all(is_safe) {
            self.files.push(names.into_iter().map(str::to_owned).collect());
        }
    }

    /// Returns the authors, or the editors of a work without authors.
    pub fn authors(&self) -> impl Iterator<Item = &str> {
        let authors = self.get(Field::Author);
        let own = if authors.is_empty() { self.get(Field::Editor) } else { authors };
        own.lines().map(str::trim).filter(|name| !name.is_empty())
    }

    /// Returns the family name of the first author.
    pub fn first_author(&self) -> &str {
        family(self.authors().next().unwrap_or_default())
    }

    /// Returns the four digits of the year.
    pub fn year(&self) -> Option<&str> {
        [Field::Year, Field::Date].into_iter().find_map(|field| {
            let digits = self.get(field).split(|letter: char| !letter.is_ascii_digit());
            digits.into_iter().find(|digits| digits.len() == 4)
        })
    }

    /// Returns the DOI in lowercase and without the address of a server.
    pub fn doi(&self) -> Option<String> {
        doi(self.get(Field::Doi))
    }

    fn size(&self) -> usize {
        let files = self.files.iter().flatten().map(String::len);
        self.values.values().map(|value| value.len() + 64).chain(files).sum()
    }
}

/// Returns the DOI in a string, in lowercase and without the address of a server.
pub fn doi(text: &str) -> Option<String> {
    let start = text.find("10.")?;
    let doi = text[start..].split_whitespace().next()?.trim_end_matches(['.', ',', ';']);
    doi.contains('/').then(|| doi.to_lowercase())
}

/// Returns the family name of a person. A comma follows it, as in the author list of EndNote.
pub fn family(name: &str) -> &str {
    match name.split_once(',') {
        Some((family, _)) => family.trim(),
        None => name.split_whitespace().next_back().unwrap_or_default(),
    }
}

/// Removes the marks and line endings that differ between the formats.
fn clean(value: &str) -> String {
    let value = value.replace("\r\n", "\n").replace('\r', "\n").replace('\u{feff}', "");
    let value = value.trim();
    match value.char_indices().nth(LONGEST_VALUE) {
        Some((end, _)) => value[..end].to_owned(),
        None => value.to_owned(),
    }
}

/// The references that are read so far.
#[derive(Default)]
struct Content {
    references: Vec<Reference>,
    size: usize,
}

impl Content {
    fn add(&mut self, reference: Reference) -> Result<(), String> {
        self.size += reference.size();
        if self.references.len() == MOST_REFERENCES || self.size > LARGEST_LIBRARY {
            return Err("The library is too large for this plugin".into());
        }
        self.references.push(reference);
        Ok(())
    }
}

/// Reads all references of a library. The error is for the user.
pub async fn read(files: &impl Files, found: &Found) -> Result<Library, String> {
    let mut library = Library { name: found.name.clone(), ..Library::default() };
    if let Some(data) = &found.data {
        library.attachments = Some(path::join(data, "PDF"));
    }
    let stamp = stamp(files, found).await;
    (library.references, library.note) = match found.format {
        Format::Database => read_database(files, &found.file).await?,
        Format::Xml => export::read(files, &found.file, export::XML).await?,
        Format::Ris => export::read(files, &found.file, export::RIS).await?,
    };
    if stamp == self::stamp(files, found).await {
        library.stamp = stamp.unwrap_or_default();
    }
    Ok(library)
}

/// Whether the files of a library look the same as when it was read.
pub async fn is_current(files: &impl Files, found: &Found, library: &Library) -> bool {
    !library.stamp.is_empty() && stamp(files, found).await.is_ok_and(|stamp| stamp == library.stamp)
}

async fn stamp(files: &impl Files, found: &Found) -> Result<Vec<Vec<u8>>, String> {
    match found.format {
        Format::Database => {
            sqlite::stamp(files, &found.file).await.map_err(|fault| fault.to_string())
        }
        Format::Xml | Format::Ris => export::stamp(files, &found.file).await,
    }
}

/// Reads a database, and starts again if EndNote has written in the meantime.
async fn read_database(
    files: &impl Files,
    file: &str,
) -> Result<(Vec<Reference>, Option<String>), String> {
    let name = path::name(file);
    let mut result = Err(Fault::Other);
    for _ in 0..ATTEMPTS {
        result = database::read(files, file).await;
        if !matches!(result, Ok((_, State { is_whole: false, .. })) | Err(Fault::Damaged(_))) {
            break;
        }
    }
    let (references, state) = result.map_err(|fault| match fault {
        Fault::Other => format!(
            "{name} is not a database of EndNote X9.3 or later. Export the library as XML in \
             EndNote, and store the file in this folder"
        ),
        fault => format!("{name}: {fault}"),
    })?;
    let note = match state {
        State { is_whole: false, .. } => "EndNote is writing, so some references can be old",
        State { has_newest: false, .. } => {
            "EndNote is changing the library, so the newest changes can be missing"
        }
        _ => return Ok((references, None)),
    };
    Ok((references, Some(note.into())))
}

/// The state of a database in comparison with the one in EndNote.
#[derive(Clone, Copy, Debug)]
struct State {
    /// Whether EndNote has not written while this plugin was reading.
    is_whole: bool,
    has_newest: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(values: &[(Field, &str)]) -> Reference {
        Reference::new("", values)
    }

    #[test]
    fn a_value_has_one_form_for_all_sources() {
        let reference = with(&[
            (Field::Author, "\u{feff}Garcia, Ana\rM\u{fc}ller, J\u{f6}rg\r\n"),
            (Field::Title, "  "),
            (Field::Keywords, "a"),
            (Field::Keywords, "b"),
        ]);
        assert_eq!(reference.get(Field::Author), "Garcia, Ana\nM\u{fc}ller, J\u{f6}rg");
        assert_eq!(reference.get(Field::Keywords), "a\nb");
        assert_eq!(reference.values().count(), 2);
        assert_eq!(clean(&"\u{e9}".repeat(LONGEST_VALUE + 1)).chars().count(), LONGEST_VALUE);
    }

    #[test]
    fn the_first_author_has_a_family_name() {
        for (author, family) in [
            ("Garcia, Ana\nOsei, Kwame", "Garcia"),
            ("van der Berg, Jan", "van der Berg"),
            ("Ana Garcia", "Garcia"),
            ("Institute of Water,", "Institute of Water"),
            ("", ""),
        ] {
            assert_eq!(with(&[(Field::Author, author)]).first_author(), family);
        }
        assert_eq!(with(&[(Field::Editor, "Lindqvist, Per")]).first_author(), "Lindqvist");
    }

    #[test]
    fn a_year_has_four_digits() {
        assert_eq!(with(&[(Field::Year, "c. 1999a")]).year(), Some("1999"));
        assert_eq!(
            with(&[(Field::Year, "in press"), (Field::Date, "3 May 2020")]).year(),
            Some("2020")
        );
        assert_eq!(with(&[(Field::Year, "12345")]).year(), None);
    }

    #[test]
    fn a_doi_has_one_form() {
        let expected = Some("10.1000/a(b)".to_owned());
        for text in [
            "10.1000/A(b)",
            "https://doi.org/10.1000/a(b)",
            "doi: 10.1000/a(b). ",
            "x 10.1000/a(b) y",
        ] {
            assert_eq!(doi(text), expected, "{text}");
        }
        assert_eq!((doi("10.1000"), doi("")), (None, None));
    }

    #[test]
    fn an_attached_file_stays_in_its_folder() {
        let mut reference = Reference::default();
        for file in [
            "internal-pdf://012/A b.pdf",
            r"345\c.pdf",
            "../a.pdf",
            "a/../../b.pdf",
            "/etc/a.pdf",
            r"C:\a.pdf",
            r"\\server\a.pdf",
            "",
        ] {
            reference.attach(file);
        }
        assert_eq!(reference.files, [["012", "A b.pdf"], ["345", "c.pdf"]]);
    }
}
