//! The entries of a `.bib` file.

use crate::library::{Field, Reference};
use crate::work::Work;

/// An entry of a `.bib` file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub key: String,
    /// The names in lowercase, and the values without their outer braces or quotes.
    fields: Vec<(String, String)>,
}

impl Entry {
    pub fn work(&self) -> Work {
        Work::of_entry(|name| {
            let field = self.fields.iter().find(|(own, _)| own == name);
            field.map(|(_, value)| value.clone())
        })
    }
}

/// Returns the entries of a file. The rest after a brace that never closes is ignored.
pub fn entries(text: &str) -> Vec<Entry> {
    let mut entries = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find('@') {
        rest = &rest[start + 1..];
        let end = rest.find(|letter: char| !letter.is_ascii_alphanumeric()).unwrap_or(rest.len());
        let (kind, body) = rest.split_at(end);
        let body = body.trim_start();
        let close = match body.chars().next() {
            Some('{') => '}',
            Some('(') => ')',
            _ => continue,
        };
        let Some(length) = closing(&body[1..], close) else { break };
        let content = &body[1..=length];
        rest = &body[length + 2..];
        if !["comment", "string", "preamble"].iter().any(|own| kind.eq_ignore_ascii_case(own))
            && let Some((key, fields)) = content.split_once(',')
        {
            entries.push(Entry { key: key.trim().to_owned(), fields: read_fields(fields) });
        }
    }
    entries
}

/// Returns the position of the first `close` outside braces.
fn closing(text: &str, close: char) -> Option<usize> {
    let (mut depth, mut is_escaped) = (0_usize, false);
    for (at, letter) in text.char_indices() {
        match letter {
            _ if is_escaped => is_escaped = false,
            '\\' => is_escaped = true,
            _ if letter == close && depth == 0 => return Some(at),
            '{' => depth += 1,
            '}' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    None
}

fn read_fields(text: &str) -> Vec<(String, String)> {
    let mut fields = Vec::new();
    let mut rest = text;
    while let Some((name, after)) = rest.split_once('=') {
        let after = after.trim_start();
        let (start, length) = match after.chars().next() {
            Some('{') => (1, closing(&after[1..], '}')),
            Some('"') => (1, closing(&after[1..], '"')),
            _ => (0, after.find([',', '\n'])),
        };
        let end = length.map_or(after.len(), |length| start + length);
        let name = name.trim_matches(|letter: char| letter == ',' || letter.is_whitespace());
        fields.push((name.to_lowercase(), after[start..end].trim().to_owned()));
        rest = after.get(end + start..).unwrap_or_default();
    }
    fields
}

/// Returns the entry of a reference. It ends with a line break.
pub fn entry(reference: &Reference, key: &str) -> String {
    let get = |field| reference.get(field);
    let kind = kind(reference);
    let is_edited = reference.kind == "Edited Book" || get(Field::Author).is_empty();
    let mut fields: Vec<(&str, String)> = Vec::new();
    let mut add = |name, value: String| {
        if !value.is_empty() {
            fields.push((name, value));
        }
    };
    let names = |field| {
        let names = reference.get(field).lines().map(person).filter(|name| !name.is_empty());
        names.collect::<Vec<_>>().join(" and ")
    };
    if is_edited {
        let field = if get(Field::Author).is_empty() { Field::Editor } else { Field::Author };
        add("editor", names(field));
    } else {
        add("author", names(Field::Author));
    }
    add("title", title(get(Field::Title)));
    match kind {
        "article" => add("journal", escape(get(Field::Journal))),
        "incollection" | "inproceedings" => {
            add("booktitle", title(get(Field::Journal)));
            if !is_edited {
                add("editor", names(Field::Editor));
            }
        }
        "book" => add("series", escape(get(Field::Journal))),
        _ => {}
    }
    add("year", reference.year().unwrap_or_default().to_owned());
    add("volume", escape(get(Field::Volume)));
    add("number", escape(get(Field::Number)));
    add("pages", pages(get(Field::Pages)));
    add("edition", escape(get(Field::Edition)));
    let publisher = match kind {
        "phdthesis" | "mastersthesis" => "school",
        "techreport" => "institution",
        _ => "publisher",
    };
    add(publisher, escape(get(Field::Publisher)));
    add("address", escape(get(Field::Place)));
    let isbn = get(Field::Isbn).lines().next().unwrap_or_default();
    add(if kind == "article" { "issn" } else { "isbn" }, escape(isbn));
    let doi = reference.doi().map_or_default(|doi| address(&doi));
    // The address of a work with a DOI is often only the way through a library or a search.
    if doi.is_empty() {
        add("url", address(get(Field::Url).lines().next().unwrap_or_default()));
    }
    add("doi", doi);
    let fields = fields.iter().map(|(name, value)| format!("  {name} = {{{value}}}"));
    let fields = fields.collect::<Vec<_>>().join(",\n");
    format!("@{kind}{{{key},\n{fields}\n}}\n")
}

fn kind(reference: &Reference) -> &'static str {
    match &*reference.kind {
        "Journal Article" | "Electronic Article" | "Magazine Article" | "Newspaper Article" => {
            "article"
        }
        "Book" | "Edited Book" | "Electronic Book" => "book",
        "Book Section" | "Electronic Book Section" => "incollection",
        "Conference Paper" | "Conference Proceedings" => "inproceedings",
        "Thesis" => {
            let is_master = reference.get(Field::WorkType).to_lowercase().contains("master");
            if is_master { "mastersthesis" } else { "phdthesis" }
        }
        "Report" => "techreport",
        "Unpublished Work" | "Manuscript" => "unpublished",
        _ => "misc",
    }
}

/// Returns a name for a list of authors. In EndNote, the suffix is after the given names, and a comma
/// at the end marks an organization.
fn person(name: &str) -> String {
    let name = name.trim();
    if let Some(organization) = name.strip_suffix(',') {
        return format!("{{{}}}", escape(organization.trim()));
    }
    let parts: Vec<_> = name.split(',').map(|part| escape(part.trim())).collect();
    match &*parts {
        [family, given, suffix] => format!("{family}, {suffix}, {given}"),
        // The word would end the name.
        _ if parts.iter().any(|part| part.split(' ').any(|word| word == "and")) => {
            format!("{{{}}}", parts.join(", "))
        }
        _ => parts.join(", "),
    }
}

/// Returns a title whose names keep their capital letters. The styles can write the other words in
/// lowercase.
fn title(title: &str) -> String {
    let words: Vec<_> = title.split_whitespace().collect();
    let is_large = |word: &&str| {
        word.chars().find(|letter| letter.is_alphabetic()).is_some_and(char::is_uppercase)
    };
    let long = words.iter().skip(1).filter(|word| word.chars().count() > 3);
    let (large, small): (Vec<&&str>, Vec<&&str>) = long.partition(|word| is_large(word));
    // Only names have a capital letter in a title where most words do not have one.
    let has_names = large.len() < small.len();
    let mut is_start = true;
    let words = words.iter().map(|word| {
        let letters = word.chars().filter(|letter| letter.is_alphabetic());
        let is_name =
            letters.skip(1).any(char::is_uppercase) || has_names && !is_start && is_large(word);
        is_start = word.ends_with([':', '.', '?', '!']);
        if is_name { format!("{{{}}}", escape(word)) } else { escape(word) }
    });
    words.collect::<Vec<_>>().join(" ")
}

fn pages(pages: &str) -> String {
    let parts = pages.split(['-', '\u{2013}', '\u{2014}']).map(str::trim);
    let parts: Vec<_> = parts.filter(|part| !part.is_empty()).map(escape).collect();
    parts.join("--")
}

/// Writes the signs of TeX as text.
fn escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for letter in text.chars() {
        match letter {
            '\\' => escaped.push_str("\\textbackslash{}"),
            '~' => escaped.push_str("\\textasciitilde{}"),
            '^' => escaped.push_str("\\textasciicircum{}"),
            '{' | '}' | '&' | '%' | '$' | '#' | '_' => escaped.extend(['\\', letter]),
            _ if letter.is_control() => escaped.push(' '),
            _ => escaped.push(letter),
        }
    }
    escaped
}

/// Returns an address without the signs that would end the value.
fn address(text: &str) -> String {
    let mut address = String::with_capacity(text.len());
    for letter in text.trim().chars() {
        match letter {
            '{' => address.push_str("%7B"),
            '}' => address.push_str("%7D"),
            '\\' => address.push_str("%5C"),
            ' ' => address.push_str("%20"),
            _ if letter.is_control() => {}
            _ => address.push(letter),
        }
    }
    address
}

/// Returns the text to add at the end of a file for a new entry.
pub fn addition(text: &str, entry: &str) -> String {
    let gap = match text {
        "" => "",
        _ if text.ends_with("\n\n") => "",
        _ if text.ends_with('\n') => "\n",
        _ => "\n\n",
    };
    format!("{gap}{entry}")
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn an_article_has_its_journal() {
        let article = Reference::new(
            "Journal Article",
            &[
                (Field::Author, "Garcia, Ana\nM\u{fc}ller, J\u{f6}rg, Jr."),
                (Field::Year, "2019"),
                (Field::Title, "The growth of DNA & algae in Lake_1 near Oslo: A study"),
                (Field::Journal, "Journal of Rivers"),
                (Field::Volume, "12"),
                (Field::Pages, "45-67"),
                (Field::Doi, "https://doi.org/10.1000/Rivers_12"),
                (Field::Url, "https://example.org"),
                (Field::Abstract, "Long"),
            ],
        );
        let expected = "@article{garcia2019growth,\n  \
            author = {Garcia, Ana and M\u{fc}ller, Jr., J\u{f6}rg},\n  \
            title = {The growth of {DNA} \\& algae in {Lake\\_1} near {Oslo:} A study},\n  \
            journal = {Journal of Rivers},\n  \
            year = {2019},\n  \
            volume = {12},\n  \
            pages = {45--67},\n  \
            doi = {10.1000/rivers_12}\n}\n";
        assert_eq!(entry(&article, "garcia2019growth"), expected);
    }

    #[test]
    fn each_type_has_its_fields() {
        let has = |kind: &str, values: &[(Field, &str)], parts: &[&str]| {
            let text = entry(&Reference::new(kind, values), "k");
            for part in parts {
                assert!(text.contains(part), "{part} in {text}");
            }
        };
        let publisher = (Field::Publisher, "Press");
        let journal = (Field::Journal, "Deserts");
        let editor = (Field::Editor, "Lindqvist, Per");
        let author = (Field::Author, "Osei, K.");
        has(
            "Book Section",
            &[author, journal, editor, publisher],
            &[
                "@incollection{k,",
                "booktitle = {Deserts}",
                "editor = {Lindqvist, Per}",
                "publisher = {Press}",
            ],
        );
        has(
            "Conference Paper",
            &[author, journal],
            &["@inproceedings{k,", "booktitle = {Deserts}"],
        );
        has("Edited Book", &[author], &["@book{k,\n  editor = {Osei, K.}"]);
        has("Thesis", &[publisher], &["@phdthesis{k,", "school = {Press}"]);
        has("Thesis", &[(Field::WorkType, "Master's thesis")], &["@mastersthesis{k,"]);
        has("Report", &[publisher], &["@techreport{k,", "institution = {Press}"]);
        has(
            "Type 77",
            &[(Field::Url, "https://a.org/b_c?x=%7B&y={ }")],
            &["@misc{k,", "url = {https://a.org/b_c?x=%7B&y=%7B%20%7D}"],
        );
        has(
            "Web Page",
            &[(Field::Author, "Institute of Sand and Water,")],
            &["author = {{Institute of Sand and Water}}"],
        );
        has(
            "Book",
            &[(Field::Title, "The Growth of River Algae"), (Field::Isbn, "1\n2")],
            &["title = {The Growth of River Algae}", "isbn = {1}"],
        );
    }

    #[test]
    fn the_entries_of_a_file_are_found() {
        let text = r#"
            % a comment with garcia@example.org
            @comment{ @article{no, title = {x}} }
            @string(j = "Journal")
            @Article { one ,
              Title = {The {G}rowth of \{ algae},
              author = "Garcia, Ana and M\"{u}ller, J.", year = 2019,
              journal = j # " B",
            }
            @book(two, title = {Dunes}, date = {2011-05}, DOI = {https://doi.org/10.1/X})
            @misc{three}
            @misc{four, title = {open"#;
        let all = entries(text);
        let keys: Vec<_> = all.iter().map(|entry| &*entry.key).collect();
        assert_eq!(keys, ["one", "two"]);
        let growth = Reference::new(
            "",
            &[
                (Field::Author, "Garcia, A."),
                (Field::Year, "2019"),
                (Field::Title, "The growth of algae"),
            ],
        );
        assert!(all[0].work().is_same(&Work::of(&growth)));
        assert_eq!(all[1].work().doi.as_deref(), Some("10.1/x"));
    }

    #[test]
    fn a_new_entry_has_an_empty_line_before_it() {
        for (text, gap) in [("", ""), ("a", "\n\n"), ("a\n", "\n"), ("a\n\n", "")] {
            assert_eq!(addition(text, "@b"), format!("{gap}@b"));
        }
    }

    proptest! {
        #[test]
        fn a_written_entry_is_found_again(
            author in "[a-zA-Z{}&%\\\\\"\u{e9} ,@]{0,20}", title in "[a-zA-Z{}#\\\\\"\u{e9} :@_~]{1,30}",
            address in "[a-z{}\\\\\"%/@]{0,20}", before in "[a-z\\n %]{0,9}",
        ) {
            let own = Reference::new("Book", &[
                (Field::Author, &author), (Field::Title, &title), (Field::Url, &address),
                (Field::Journal, &title), (Field::Year, "2001"),
            ]);
            let text = addition(&before, &entry(&own, "k"));
            let found = entries(&format!("{before}{text}{}", entry(&own, "l")));
            let keys: Vec<_> = found.iter().map(|entry| &*entry.key).collect();
            prop_assert_eq!(keys, ["k", "l"]);
            prop_assert_eq!(found[0].fields.last().map(|field| &*field.1), found[1].fields.last().map(|field| &*field.1));
        }

        #[test]
        fn any_text_can_be_read(text in "[@a-c{}()=\",\\\\\\n \u{e9}#]{0,60}") {
            for entry in entries(&text) {
                entry.work();
            }
        }
    }
}
