//! What the host tells about a folder.
#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod shared;

use std::fs;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use shared::talk;
use text_editor_protocol::{
    Answer, Call, Folder, FromHost, Item, ItemKind, Problem, Reply, Standing, Step, Work,
};

fn text(path: &Path) -> String {
    path.to_str().unwrap().to_owned()
}

/// Makes one call and returns its answer.
fn ask(call: Call) -> Result<Answer, Problem> {
    let said = talk(Path::new("no data"), vec![call]);
    let answer = said.into_iter().find_map(|message| match message {
        FromHost::Reply(Reply { id: 1, result }) => Some(result),
        _ => None,
    });
    answer.unwrap()
}

fn folder(call: Call) -> Folder {
    let Answer::Folder(mut folder) = ask(call).unwrap() else { panic!("not a folder") };
    folder.items.sort_by(|one, other| one.name.cmp(&other.name));
    folder
}

fn list(path: &Path) -> Folder {
    folder(Call::List { path: text(path) })
}

fn item<'a>(folder: &'a Folder, name: &str) -> &'a Item {
    folder.items.iter().find(|item| item.name == name).unwrap()
}

#[test]
fn a_folder_has_its_files_with_their_sizes_and_times() {
    let place = tempfile::tempdir().unwrap();
    fs::write(place.path().join("a.txt"), "four").unwrap();
    fs::create_dir(place.path().join("sub")).unwrap();
    let file = fs::File::options().write(true).open(place.path().join("a.txt")).unwrap();
    file.set_modified(UNIX_EPOCH + Duration::from_secs(1_000_000_000)).unwrap();
    drop(file);
    let folder = list(place.path());
    assert_eq!(folder.path, text(&dunce::canonicalize(place.path()).unwrap()));
    let names: Vec<_> = folder.items.iter().map(|item| item.name.as_str()).collect();
    assert_eq!(names, ["a.txt", "sub"]);
    let file = item(&folder, "a.txt");
    assert_eq!((&file.kind, file.size, file.changed), (&ItemKind::File, 4, Some(1_000_000_000)));
    assert!(file.mode.starts_with("-rw") && file.mode.len() == 10, "{}", file.mode);
    let sub = item(&folder, "sub");
    assert_eq!(sub.kind, ItemKind::Folder);
    assert!(sub.mode.starts_with("drwx"), "{}", sub.mode);
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
    assert!(now.abs_diff(sub.changed.unwrap().cast_unsigned()) < 60);
}

#[test]
fn an_opened_folder_is_listed() {
    let place = tempfile::tempdir().unwrap();
    fs::write(place.path().join("a.txt"), "").unwrap();
    let folder = folder(Call::Open { path: text(place.path()) });
    assert_eq!(folder.items.len(), 1);
}

#[test]
fn a_folder_that_is_not_there_is_reported() {
    let place = tempfile::tempdir().unwrap();
    let missing = ask(Call::List { path: text(&place.path().join("no")) });
    assert!(matches!(missing, Err(Problem::System(_))), "{missing:?}");
    fs::write(place.path().join("a.txt"), "").unwrap();
    let file = ask(Call::List { path: text(&place.path().join("a.txt")) });
    assert!(matches!(file, Err(Problem::System(_))), "{file:?}");
}

#[cfg(unix)]
#[test]
fn rights_links_and_owners_are_those_of_ls() {
    use std::os::unix::fs::{PermissionsExt, symlink};

    let place = tempfile::tempdir().unwrap();
    let path = |name| place.path().join(name);
    fs::create_dir(path("sub")).unwrap();
    for (name, mode) in [("run", 0o750), ("set", 0o4755), ("capital", 0o2644)] {
        fs::write(path(name), "x").unwrap();
        fs::set_permissions(path(name), fs::Permissions::from_mode(mode)).unwrap();
    }
    fs::set_permissions(path("sub"), fs::Permissions::from_mode(0o1777)).unwrap();
    symlink("sub", path("to-sub")).unwrap();
    symlink("gone", path("to-gone")).unwrap();
    let folder = list(place.path());
    let link = |target: &str, is_folder| ItemKind::Link { target: target.into(), is_folder };
    assert_eq!(item(&folder, "to-sub").kind, link("sub", true));
    assert_eq!(item(&folder, "to-gone").kind, link("gone", false));
    let output = Command::new("ls").arg("-lA").arg(place.path()).output().unwrap();
    let output = String::from_utf8(output.stdout).unwrap();
    for Item { name, mode, links, owner, group, size, .. } in &folder.items {
        let has_name = |words: &Vec<&str>| words.get(8) == Some(&name.as_str());
        let mut lines = output.lines().map(|line| line.split_whitespace().collect());
        let words = lines.find(has_name).unwrap();
        // A dot or a plus after the rights tells of more of them.
        assert_eq!(words[0].get(..10), Some(mode.as_str()));
        assert_eq!(words[1..5], [&links.to_string(), owner, group, &size.to_string()]);
    }
}

fn git(folder: &Path, line: &str) {
    let mut git = Command::new("git");
    let output = git.arg("-C").arg(folder).args(line.split(' ')).output().unwrap();
    assert!(output.status.success(), "{output:?}");
}

/// The branch and the signs of each path.
fn standings(folder: &Path) -> (Option<String>, Vec<(String, String)>) {
    let answer = ask(Call::Standings { folder: text(folder) }).unwrap();
    let Answer::Standings { branch, standings } = answer else { panic!("{answer:?}") };
    let signs = |Standing { path, signs }| (path, signs.iter().collect());
    let mut standings: Vec<_> = standings.into_iter().map(signs).collect();
    standings.sort();
    (branch, standings)
}

#[test]
fn git_tells_what_differs_in_a_folder_and_below_it() {
    let place = tempfile::tempdir().unwrap();
    let path = |name| place.path().join(name);
    fs::create_dir_all(path("sub/deep")).unwrap();
    for name in ["same", "both", "gone", "sub/a b", "sub/deep/\u{e9}", "outside"] {
        fs::write(path(name), "one\n").unwrap();
    }
    fs::write(path(".gitignore"), "target\n").unwrap();
    for line in [
        "init --quiet -b main",
        "config user.name Test",
        "config user.email test@example.com",
        "config commit.gpgsign false",
        "add -A",
        "commit --quiet -m Start",
    ] {
        git(place.path(), line);
    }
    fs::write(path("both"), "two\n").unwrap();
    git(place.path(), "add both");
    for name in ["both", "sub/a b", "sub/deep/\u{e9}"] {
        fs::write(path(name), "three\n").unwrap();
    }
    fs::remove_file(path("gone")).unwrap();
    fs::create_dir_all(path("target/debug")).unwrap();
    fs::write(path("target/debug/x"), "").unwrap();
    fs::create_dir(path("new")).unwrap();
    fs::write(path("new/x"), "").unwrap();

    let pairs = |list: &[(&str, &str)]| -> Vec<(String, String)> {
        list.iter().map(|(path, signs)| ((*path).into(), (*signs).into())).collect()
    };
    let (branch, found) = standings(place.path());
    assert_eq!(branch.as_deref(), Some("main"));
    let all = [
        ("both", "MM"),
        ("gone", " D"),
        ("new", "??"),
        ("sub/a b", " M"),
        ("sub/deep/\u{e9}", " M"),
        ("target", "!!"),
    ];
    assert_eq!(found, pairs(&all));
    let (_, found) = standings(&path("sub"));
    assert_eq!(found, pairs(&[("a b", " M"), ("deep/\u{e9}", " M")]));
    let (_, found) = standings(&path("target/debug"));
    assert_eq!(found, pairs(&[("", "!!")]));
    let (_, found) = standings(&path("new"));
    assert_eq!(found, pairs(&[("", "??")]));
}

/// A filter converts a file for the comparison with its staged version.
#[test]
fn a_look_at_a_folder_runs_no_filter_of_its_repository() {
    let place = tempfile::tempdir().unwrap();
    let ran = place.path().join("ran.txt");
    let inner = place.path().join("inner");
    fs::create_dir(&inner).unwrap();
    let configure = |folder: &Path, name: &str, value: &str| {
        let mut git = Command::new("git");
        let output = git.arg("-C").arg(folder).args(["config", name, value]).output().unwrap();
        assert!(output.status.success(), "{output:?}");
    };
    // The outer repository has the inner one as a submodule.
    for folder in [&inner, place.path()] {
        git(folder, "init --quiet -b main");
        for (name, value) in [
            ("user.name", "Test"),
            ("user.email", "test@example.com"),
            ("commit.gpgsign", "false"),
            ("core.autocrlf", "false"),
            ("advice.addEmbeddedRepo", "false"),
        ] {
            configure(folder, name, value);
        }
        fs::write(folder.join("a.txt"), "one\n").unwrap();
        fs::write(folder.join(".gitattributes"), "a.txt filter=a=b\n").unwrap();
        git(folder, "add -A");
        git(folder, "commit --quiet -m Start");
        let command = format!("echo ran >> '{}'; cat", ran.to_str().unwrap().replace('\\', "/"));
        configure(folder, "filter.a=b.clean", &command);
        configure(folder, "filter.a=b.required", "true");
        // Git compares the contents only if the size is the same.
        fs::write(folder.join("a.txt"), "two\n").unwrap();
    }
    let (_, found) = standings(place.path());
    assert!(!ran.exists());
    assert_eq!(found, [("a.txt".into(), " M".into())]);
    git(place.path(), "status --porcelain");
    assert!(ran.exists(), "the test has no filter that runs");
}

#[test]
fn a_folder_without_a_repository_has_no_standings() {
    let place = tempfile::tempdir().unwrap();
    assert_eq!(standings(place.path()), (None, Vec::new()));
}

#[test]
fn a_work_is_planned_and_then_done() {
    let place = tempfile::tempdir().unwrap();
    let path = text(&dunce::canonicalize(place.path()).unwrap().join("new"));
    let work = Work::MakeFolder { path: path.clone() };
    let steps = vec![Step::MakeFolder { path: path.clone() }];
    assert_eq!(ask(Call::Plan { work: work.clone() }), Ok(Answer::Plan(steps.clone())));
    assert!(!Path::new(&path).exists());
    let done = Answer::Worked { work: 0, problem: None };
    assert_eq!(ask(Call::Work { steps }), Ok(done));
    assert!(Path::new(&path).is_dir());
    let problem = Problem::System(format!("{path} already exists"));
    assert_eq!(ask(Call::Plan { work }), Err(problem));
    assert!(matches!(ask(Call::TakeBack { work: 0 }), Err(Problem::System(_))), "a new host");
}

#[test]
fn the_start_of_a_file_is_read_without_opening_it() {
    let place = tempfile::tempdir().unwrap();
    let path = |name: &str| place.path().join(name);
    let read = |name: &str| ask(Call::Read { path: text(&path(name)) });
    fs::write(path("a.txt"), "one\r\ntwo\r\n").unwrap();
    assert_eq!(read("a.txt"), Ok(Answer::Text("one\ntwo\n".into())));
    fs::write(path("picture"), [0xff, 0xd8]).unwrap();
    assert_eq!(read("picture"), Err(Problem::NotText));
    // The end is in the middle of a letter.
    fs::write(path("long"), format!("x{}", "\u{e9}".repeat(300_000))).unwrap();
    let Ok(Answer::Text(long)) = read("long") else { panic!("it is a text") };
    assert!(long.len() > 100_000 && long.len() < 500_000 && long.ends_with('\u{e9}'));
    assert!(matches!(read("gone"), Err(Problem::System(_))));
    let inside = folder(Call::Read { path: text(place.path()) });
    assert_eq!(inside.items.len(), 3);
}

#[test]
fn a_preview_that_ends_in_a_line_break_has_no_carriage_return() {
    const MOST: usize = 256 * 1024;
    let place = tempfile::tempdir().unwrap();
    let read = |content: String| {
        let path = place.path().join("a.txt");
        fs::write(&path, content).unwrap();
        match ask(Call::Read { path: text(&path) }) {
            Ok(Answer::Text(text)) => text,
            other => panic!("{other:?}"),
        }
    };
    let lines = MOST / 3;
    assert_eq!(MOST - 1, lines * 3);
    // The limit is between the two characters of the last line break.
    let cut = read("a\r\n".repeat(lines) + "\r\nb");
    assert!(!cut.contains('\r'));
    assert_eq!(cut, "a\n".repeat(lines));
    // Without the limit, a carriage return belongs to the text.
    let whole = "a".repeat(MOST - 1) + "\r";
    assert_eq!(read(whole.clone()), whole);
}
