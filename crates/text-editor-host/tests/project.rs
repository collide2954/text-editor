//! What the host tells about the files of a project.
#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod shared;

use std::fs;
use std::ops::Range;
use std::path::Path;

use shared::talk;
use text_editor_protocol::{Answer, Call, FileId, FoundFile, FoundPart, FromHost, Problem, Reply};
use text_editor_text::{Change, Edit};

/// Creates files with this content, and their folders.
fn create(place: &Path, files: &[(&str, &str)]) {
    for (path, text) in files {
        let path = place.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
}

/// The answer to the last call.
fn last(calls: Vec<Call>) -> Result<Answer, Problem> {
    let last = calls.len() as u64;
    let answer = talk(Path::new("no data"), calls).into_iter().find_map(|message| match message {
        FromHost::Reply(Reply { id, result }) if id == last => Some(result),
        _ => None,
    });
    answer.unwrap()
}

fn ask(folder: &Path, all: bool) -> Result<Answer, Problem> {
    last(vec![Call::ProjectFiles { folder: folder.to_str().unwrap().into(), all }])
}

fn search(folder: &Path, input: &str, is_regex: bool) -> Call {
    let (folder, input) = (folder.to_str().unwrap().into(), input.into());
    Call::Search { folder, input, is_regex, all: false }
}

/// The path of each file with the line, the position, the text and the matches of its parts, and whether
/// the results are cut.
type Found = (Vec<(String, Vec<(usize, usize, String, Vec<Range<usize>>)>)>, bool);

fn found(calls: Vec<Call>) -> Found {
    let Answer::Found { files, is_cut, .. } = last(calls).unwrap() else { panic!() };
    let part = |part: FoundPart| (part.line, part.start, part.text, part.matches);
    let file = |file: FoundFile| (file.path, file.parts.into_iter().map(part).collect());
    (files.into_iter().map(file).collect(), is_cut)
}

/// The top folder of a project and its files.
fn files(folder: &Path, all: bool) -> (String, Vec<String>) {
    match ask(folder, all) {
        Ok(Answer::ProjectFiles { root, paths, is_cut: false }) => (root, paths),
        other => panic!("{other:?}"),
    }
}

fn full(path: &Path) -> String {
    dunce::canonicalize(path).unwrap().to_str().unwrap().to_owned()
}

#[test]
fn a_project_has_its_files_without_the_ignored_ones() {
    let place = tempfile::tempdir().unwrap();
    let own = [
        (".git/config", ""),
        (".git/info/exclude", "notes.txt\n"),
        (".gitignore", "target/\n*.log\n"),
        (".github/check.yml", ""),
        ("notes.txt", ""),
        ("src/.gitignore", "!keep.log\nb.rs\n"),
        ("src/a.rs", ""),
        ("src/b.rs", ""),
        ("src/keep.log", ""),
        ("src/other.log", ""),
        ("target/debug/a", ""),
    ];
    create(place.path(), &own);
    let shown = [".github/check.yml", ".gitignore", "src/.gitignore", "src/a.rs", "src/keep.log"];
    let found = files(&place.path().join("src"), false);
    assert_eq!(found, (full(place.path()), shown.map(str::to_owned).to_vec()));
    let all: Vec<_> = own[2..].iter().map(|(path, _)| (*path).to_owned()).collect();
    let mut found = files(place.path(), true).1;
    found.sort_by_key(|path| all.iter().position(|own| own == path));
    assert_eq!(found, all);
}

#[test]
fn a_build_file_marks_a_project_without_a_repository() {
    let place = tempfile::tempdir().unwrap();
    let own = [(".gitignore", "*\n"), ("a/pixi.toml", ""), ("a/b/c.py", ""), ("d.txt", "")];
    create(place.path(), &own);
    // The rules above the project do not count.
    let shown = ["b/c.py", "pixi.toml"].map(str::to_owned).to_vec();
    assert_eq!(files(&place.path().join("a/b"), false), (full(&place.path().join("a")), shown));
}

#[test]
fn a_folder_without_a_project_has_its_own_files() {
    let place = tempfile::tempdir().unwrap();
    create(place.path(), &[("a/b/c.txt", ""), ("d.txt", "")]);
    let folder = place.path().join("a");
    assert_eq!(files(&folder, false), (full(&folder), vec!["b/c.txt".to_owned()]));
}

#[test]
fn the_home_folder_is_no_project() {
    let home = dunce::canonicalize(std::env::home_dir().unwrap()).unwrap();
    let problem = ask(&home, false).unwrap_err();
    let text = format!("{} is not in a project", home.display());
    assert_eq!(problem, Problem::System(text));
}

#[test]
fn a_missing_folder_is_reported() {
    let place = tempfile::tempdir().unwrap();
    let missing = ask(&place.path().join("no"), false);
    assert!(matches!(missing, Err(Problem::System(_))), "{missing:?}");
}

#[cfg(unix)]
#[test]
fn a_link_to_a_file_is_a_file() {
    let place = tempfile::tempdir().unwrap();
    create(place.path(), &[(".git/HEAD", ""), ("a/b.txt", "")]);
    let link = |target: &str, name: &str| {
        std::os::unix::fs::symlink(target, place.path().join(name)).unwrap();
    };
    link("a/b.txt", "file");
    link("a", "folder");
    link("missing", "broken");
    assert_eq!(files(place.path(), false).1, ["a/b.txt", "file"]);
}

#[test]
fn a_search_returns_the_lines_with_matches() {
    let place = tempfile::tempdir().unwrap();
    let own = [
        (".git/config", "foo"),
        (".gitignore", "*.log\n"),
        ("a.txt", "é foo\nFoo foo\nbar\r\n\nx foo"),
        ("b/windows.txt", "one\r\ntwo\r\nfoo\r\n"),
        ("c.log", "foo"),
        ("d.bin", "foo\0"),
        ("e.txt", "none"),
    ];
    create(place.path(), &own);
    fs::write(place.path().join("f.txt"), b"foo\xff").unwrap();
    let part = |line, start, text: &str, matches: &[[usize; 2]]| {
        (line, start, text.to_owned(), matches.iter().map(|[from, to]| *from..*to).collect())
    };
    let files = vec![
        (
            "a.txt".to_owned(),
            vec![
                part(0, 0, "é foo\nFoo foo", &[[2, 5], [6, 9], [10, 13]]),
                part(4, 20, "x foo", &[[2, 5]]),
            ],
        ),
        ("b/windows.txt".to_owned(), vec![part(2, 8, "foo", &[[0, 3]])]),
    ];
    assert_eq!(found(vec![search(place.path(), "foo", false)]), (files, false));
    // A match can have more than one line.
    let files = vec![("a.txt".to_owned(), vec![part(0, 0, "é foo\nFoo foo", &[[2, 9]])])];
    assert_eq!(found(vec![search(place.path(), r"foo\nF\w+", true)]), (files, false));
}

#[test]
fn a_search_has_the_unsaved_changes_and_the_new_files() {
    let place = tempfile::tempdir().unwrap();
    create(place.path(), &[(".git/HEAD", ""), ("a.txt", "old"), ("b.txt", "old")]);
    let path = |name: &str| place.path().join(name).to_str().unwrap().to_owned();
    let edit = |file, range: Range<usize>, text: &str| Call::Edit {
        file: FileId(file),
        change: Change::new(vec![Edit::new(range, text)]).unwrap(),
    };
    let calls = [
        Call::Open { path: path("b.txt") },
        edit(0, 0..3, "\nnew"),
        Call::Open { path: path("c.txt") },
        edit(1, 0..0, "new"),
    ];
    let search_for = |input| found([&calls[..], &[search(place.path(), input, false)]].concat()).0;
    let line = |path: &str, line, start, text: &str| {
        (path.to_owned(), vec![(line, start, text.to_owned(), std::iter::once(0..3).collect())])
    };
    assert_eq!(search_for("new"), [line("b.txt", 1, 1, "new"), line("c.txt", 0, 0, "new")]);
    assert_eq!(search_for("old"), [line("a.txt", 0, 0, "old")]);
}

#[test]
fn a_search_ends_after_the_most_lines() {
    let place = tempfile::tempdir().unwrap();
    let lines = "foo\n".repeat(1500);
    let own = ["a", "b", "c", "d", "e", "f"].map(|name| (name, lines.as_str()));
    create(place.path(), &own);
    let (files, is_cut) = found(vec![search(place.path(), "foo", false)]);
    assert!(is_cut);
    let count = |parts: &[(usize, usize, String, Vec<Range<usize>>)]| -> usize {
        parts.iter().map(|(.., matches)| matches.len()).sum()
    };
    let counts: Vec<_> = files.iter().map(|(path, parts)| (path.as_str(), count(parts))).collect();
    assert_eq!(counts, [("a", 1500), ("b", 1500), ("c", 1500), ("d", 500)]);
    // Two parts next to each other do not overlap.
    let parts = &files[0].1;
    assert_eq!((parts[1].0, parts[1].1), (100, 400));
}

#[test]
fn a_very_long_line_is_cut_around_its_matches() {
    let place = tempfile::tempdir().unwrap();
    let text = format!("{}foo{}foo foo", "é".repeat(5000), "x".repeat(5000));
    create(place.path(), &[("a", &text)]);
    let (files, is_cut) = found(vec![search(place.path(), "foo", false)]);
    let starts = |part: &(usize, usize, String, Vec<Range<usize>>)| {
        let matches: Vec<_> = part.3.iter().map(|found| found.start).collect();
        (part.1, part.2.len(), matches)
    };
    let parts: Vec<_> = files[0].1.iter().map(starts).collect();
    assert_eq!(parts, [(4500, 2003, vec![500]), (9003, 1007, vec![1000, 1004])]);
    assert!(!is_cut);
}

#[test]
fn an_invalid_regular_expression_is_reported() {
    let place = tempfile::tempdir().unwrap();
    let problem = last(vec![search(place.path(), "(", true)]).unwrap_err();
    assert_eq!(problem, Problem::System("Unclosed group".into()));
}

/// Without them, a replacement in the project would leave out a file, and the user would not know.
#[cfg(unix)]
#[test]
fn a_file_with_a_tab_or_a_line_break_in_its_name_is_found() {
    let place = tempfile::tempdir().unwrap();
    create(place.path(), &[(".git/HEAD", ""), ("a\tb.txt", "foo"), ("c\nd.txt", "foo")]);
    assert_eq!(files(place.path(), false).1, ["a\tb.txt", "c\nd.txt"]);
    let found = found(vec![search(place.path(), "foo", false)]).0;
    let paths: Vec<_> = found.iter().map(|(path, _)| path.as_str()).collect();
    assert_eq!(paths, ["a\tb.txt", "c\nd.txt"]);
}

#[cfg(unix)]
#[test]
fn a_search_reads_a_linked_file_once() {
    let place = tempfile::tempdir().unwrap();
    create(place.path(), &[(".git/HEAD", ""), ("a.txt", "foo")]);
    std::os::unix::fs::symlink("a.txt", place.path().join("b.txt")).unwrap();
    assert_eq!(found(vec![search(place.path(), "foo", false)]).0.len(), 1);
}
