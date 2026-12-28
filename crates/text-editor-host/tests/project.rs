//! What the host tells about the files of a project.
#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod shared;

use std::fs;
use std::path::Path;

use shared::talk;
use text_editor_protocol::{Answer, Call, FromHost, Problem, Reply};

/// Creates files with this content, and their folders.
fn create(place: &Path, files: &[(&str, &str)]) {
    for (path, text) in files {
        let path = place.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
}

fn ask(folder: &Path, all: bool) -> Result<Answer, Problem> {
    let call = Call::ProjectFiles { folder: folder.to_str().unwrap().into(), all };
    let said = talk(Path::new("no data"), vec![call]);
    let answer = said.into_iter().find_map(|message| match message {
        FromHost::Reply(Reply { id: 1, result }) => Some(result),
        _ => None,
    });
    answer.unwrap()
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
