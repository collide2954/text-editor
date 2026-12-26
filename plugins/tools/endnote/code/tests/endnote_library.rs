//! Tests of the ways to a library: the folder, the database and the exported files.
#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod shared;

use proptest::prelude::*;
use shared::{Memory, now, sample};
use wasm_plugin_endnote::library::{
    Field, Format, Found, Library, Reference, find, is_current, read,
};

const DATABASE: &str = "Papers.Data/sdb/sdb.eni";

/// Reads the only library in a folder.
fn only(files: &Memory, folder: &str) -> Library {
    let found = now(find(files, folder)).unwrap();
    assert_eq!(found.len(), 1, "{found:?}");
    now(read(files, &found[0])).unwrap()
}

fn titles(library: &Library) -> Vec<&str> {
    library.references.iter().map(|reference| reference.get(Field::Title)).collect()
}

#[test]
fn a_database_has_all_references_outside_the_trash() {
    let library = only(&Memory::samples(&["Papers.enl", DATABASE]), "/l");
    assert_eq!(
        (&*library.name, library.attachments.as_deref()),
        ("Papers", Some("/l/Papers.Data/PDF"))
    );
    assert_eq!(library.note, None);
    let titles = titles(&library);
    assert_eq!(titles.len(), 9);
    assert!(!titles.contains(&"In the trash"));
    let first = &library.references[0];
    assert_eq!((&*first.number, &*first.kind), ("1", "Journal Article"));
    assert_eq!(first.authors().collect::<Vec<_>>(), ["Garcia, Ana", "M\u{fc}ller, J\u{f6}rg"]);
    assert_eq!((first.year(), first.doi().as_deref()), (Some("2019"), Some("10.1000/rivers.12")));
    assert_eq!(first.get(Field::Abstract), "Algae grow in rivers. ".repeat(300).trim());
    assert_eq!(first.get(Field::Keywords), "algae\nrivers");
    assert_eq!(first.files, [["0123456789", "Garcia 2019.pdf"], ["0123456789", "data.csv"]]);
    // The path of this file leads out of the folder.
    assert_eq!(library.references[2].files, Vec::<Vec<String>>::new());
    assert_eq!(library.references[8].kind, "Type 77");
}

#[test]
fn a_library_is_found_from_each_folder_of_windows_and_linux() {
    let add = |files: Memory, path: &str| files.with(path, sample(DATABASE));
    let files = add(Memory::default(), r"C:\Users\someone\Papers.Data\sdb\sdb.eni");
    let files = add(files, r"C:\Users\someone\Papers.enl");
    for folder in [r"C:\Users\someone", r"C:\Users\someone\Papers.Data"] {
        let library = only(&files, folder);
        assert_eq!(library.name, "Papers");
        assert_eq!(library.attachments.as_deref(), Some(r"C:\Users\someone\Papers.Data\PDF"));
        assert_eq!(library.references.len(), 9);
    }
    let files = add(Memory::default(), r"\\server\share\PAPERS.DATA\SDB\SDB.ENI");
    assert_eq!(only(&files, r"\\server\share").references.len(), 9);
    assert_eq!(only(&Memory::samples(&[DATABASE]), "/l/Papers.Data").references.len(), 9);
}

#[test]
fn a_folder_can_have_several_libraries() {
    let text = |files: Memory, name: &str, text: &str| files.with(&format!("/l/{name}"), text);
    let files = Memory::samples(&["Papers.enl", DATABASE, "Papers.xml", "Papers.ris"]);
    let files = files.with("/l/Other.ENL", sample("Papers.enl"));
    let files = text(text(files, "page.xml", "<html></html>"), "notes.txt", "TY is a tag");
    let files = text(files, "export.txt", "\u{feff}TY  - JOUR\nTI  - A\nER  - ");
    let found = now(find(&files, "/l")).unwrap();
    let found: Vec<_> =
        found.iter().map(|own| (&*own.name, own.format, own.data.is_some())).collect();
    assert_eq!(
        found,
        [
            ("Papers", Format::Database, true),
            ("Other", Format::Database, false),
            ("Papers.ris", Format::Ris, true),
            ("Papers.xml", Format::Xml, true),
            ("export.txt", Format::Ris, false),
        ]
    );
}

#[test]
fn the_names_of_the_libraries_differ() {
    let files = Memory::default()
        .with("/l/A.Data/sdb/sdb.eni", sample(DATABASE))
        .with("/l/A.data/sdb/sdb.eni", sample(DATABASE))
        .with("/l/A.enl", sample("Papers.enl"))
        .with("/l/B.ENL", sample("Papers.enl"))
        .with("/l/B.enl", sample("Papers.enl"));
    let found = now(find(&files, "/l")).unwrap();
    assert_eq!(found.iter().map(|own| &*own.name).collect::<Vec<_>>(), ["A", "B"]);
}

#[test]
fn a_folder_without_a_library_has_a_reason() {
    let reason = |files: &Memory| now(find(files, "/l")).unwrap_err();
    let files = Memory::default().with("/l/a.txt", "text");
    assert_eq!(reason(&files), "l does not contain an EndNote library");
    let files = files.with("/l/Papers.enlx", "PK");
    assert_eq!(reason(&files), "Papers.enlx is a compressed library. Open it in EndNote first");
    assert_eq!(reason(&Memory::default()), "/l does not exist");
    // An older EndNote stores the references in files of MySQL.
    let files = Memory::default().with("/l/Old.enl", [0; 600]).with("/l/Old.Data/rdb/refs.MYD", "");
    let found = now(find(&files, "/l")).unwrap();
    let error = now(read(&files, &found[0])).unwrap_err();
    assert!(
        error.starts_with("Old.enl is not a database of EndNote X9.3 or later. Export"),
        "{error}"
    );
}

#[test]
fn an_open_library_has_a_note() {
    let calm = sample("calm.nal");
    let files = Memory::samples(&[DATABASE]).with("/l/Papers.Data/sdb/sdb.nal", calm);
    let library = only(&files, "/l");
    assert_eq!(library.references.len(), 9);
    let note = "EndNote is changing the library, so the newest changes can be missing";
    assert_eq!(library.note.as_deref(), Some(note));
}

#[test]
fn a_library_is_current_until_a_file_changes() {
    for (name, path) in [(DATABASE, "/l/Papers.Data/sdb/sdb.eni"), ("Papers.xml", "/l/Papers.xml")]
    {
        let files = Memory::samples(&[name]);
        let found = now(find(&files, "/l")).unwrap().remove(0);
        let library = now(read(&files, &found)).unwrap();
        assert!(now(is_current(&files, &found, &library)), "{name}");
        files.change(path, |content| content[27] ^= 1);
        assert!(!now(is_current(&files, &found, &library)), "{name}");
        files.change(path, |content| content[27] ^= 1);
        assert!(now(is_current(&files, &found, &library)), "{name}");
    }
    let files = Memory::samples(&["Papers.xml"]);
    let found = now(find(&files, "/l")).unwrap().remove(0);
    let library = now(read(&files, &found)).unwrap();
    files.change("/l/Papers.xml", |content| content.push(b'\n'));
    assert!(!now(is_current(&files, &found, &library)));
}

/// Returns a value of the first two references, which all samples have.
fn compare(library: &Library, field: Field, values: [&str; 2]) {
    let own: Vec<_> = library.references.iter().map(|own| own.get(field)).collect();
    assert_eq!(own, values, "{field:?}");
}

#[test]
fn an_exported_file_has_the_same_references() {
    for name in ["Papers.xml", "Papers.ris"] {
        let library = only(&Memory::samples(&[name]), "/l");
        compare(&library, Field::Author, ["Garcia, Ana\nM\u{fc}ller, J\u{f6}rg", "Osei, Kwame"]);
        compare(&library, Field::Editor, ["", "Lindqvist, Per"]);
        compare(&library, Field::Journal, ["Journal of Rivers", "Deserts of the world"]);
        compare(&library, Field::Pages, ["45-67", "1-20"]);
        compare(&library, Field::Keywords, ["algae\nrivers", ""]);
        let kinds: Vec<_> = library.references.iter().map(|own| &*own.kind).collect();
        assert_eq!(kinds, ["Journal Article", "Book Section"]);
        let numbers: Vec<_> = library.references.iter().map(|own| &*own.number).collect();
        assert_eq!(numbers, ["1", "4"]);
        let first = &library.references[0];
        assert_eq!(
            (first.year(), first.doi().as_deref()),
            (Some("2019"), Some("10.1000/rivers.12"))
        );
        assert_eq!(first.files, [["0123456789", "Garcia 2019.pdf"]]);
        assert_eq!(library.note, None);
    }
    let library = only(&Memory::samples(&["Papers.xml"]), "/l");
    compare(&library, Field::Title, ["The growth of river algae", "Dunes at night"]);
    let first = &library.references[0];
    assert_eq!(first.get(Field::Abstract), "Water & light < 5\u{b0}.\nA second line.");
    assert_eq!(first.get(Field::Url), "https://example.org/a_b?x=1&y=2");
}

#[test]
fn a_damaged_record_is_counted() {
    let text = String::from_utf8(sample("Papers.xml")).unwrap();
    let files = Memory::default().with("/l/a.xml", text.replacen("<volume>", "<volume x=\"", 1));
    let library = only(&files, "/l");
    assert_eq!(titles(&library), ["Dunes at night"]);
    assert_eq!(library.note.as_deref(), Some("1 reference is damaged and not in the list"));
}

#[test]
fn an_exported_file_can_have_another_encoding_and_line_ending() {
    let text =
        b"TY  - THES\r\nAU  - Nov\xe1k, Eva\r\nTI  - Snow\r\nPY  - 2016\r\nER  - \r\n".repeat(2);
    let library = only(&Memory::default().with("/l/a.ris", text), "/l");
    assert_eq!(library.references.len(), 2);
    assert_eq!(library.references[1].get(Field::Author), "Nov\u{e1}k, Eva");
    assert_eq!(library.references[1].kind, "Thesis");
}

#[test]
fn a_large_file_is_read_in_parts() {
    let one = "TY  - JOUR\nTI  - Title\nAB  - ".to_owned() + &"x".repeat(700_001) + "\nER  - \n\n";
    let files = Memory::default().with("/l/a.ris", one.repeat(5));
    assert_eq!(only(&files, "/l").references.len(), 5);
    let endless = "TY  - JOUR\n".to_owned() + &"x".repeat(17 * 1024 * 1024);
    let files = Memory::default().with("/l/a.ris", endless);
    let found = now(find(&files, "/l")).unwrap();
    let error = now(read(&files, &found[0])).unwrap_err();
    assert_eq!(error, "a.ris has a reference that is too large");
}

fn read_text(format: Format, text: String) -> Result<Vec<Reference>, String> {
    let files = Memory::default().with("/l/a", text);
    let found = Found { name: "a".into(), file: "/l/a".into(), format, data: None };
    now(read(&files, &found)).map(|library| library.references)
}

proptest! {
    #[test]
    fn a_damaged_text_ends_with_a_result(
        is_xml in any::<bool>(),
        changes in prop::collection::vec((any::<prop::sample::Index>(), any::<char>(), 0..9_usize), 0..9),
    ) {
        let (name, format) =
            if is_xml { ("Papers.xml", Format::Xml) } else { ("Papers.ris", Format::Ris) };
        let mut text: Vec<char> = String::from_utf8(sample(name)).unwrap().chars().collect();
        for (at, letter, count) in changes {
            let at = at.index(text.len());
            let end = text.len().min(at + count);
            text.splice(at..end, [letter]);
        }
        prop_assert!(read_text(format, text.into_iter().collect()).is_ok());
    }

    #[test]
    fn a_line_of_an_exported_file_can_be_anything(line in "\\PC{0,12}", more in "[A-Z0-9 -]{0,9}") {
        let text = format!("TY  - JOUR\n{more}{line}\nTI  - A\nER  - ");
        prop_assert_eq!(read_text(Format::Ris, text).unwrap().len(), 1);
    }
}
