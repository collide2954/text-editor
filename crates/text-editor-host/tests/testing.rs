#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod shared;

use std::fs;
use std::path::Path;

use shared::{bring, environment, go, python, rust, talk, trust};
use text_editor_protocol::{Answer, Call, FileId, FromHost, Problem, Project, Reply};
use text_editor_text::{Change, Edit};

const FILE: FileId = FileId(0);
const TEXT: &str = "package a

// é
func TestOne(t *testing.T) {
	t.Run(\"inner\", func(t *testing.T) {
		t.Log(1)
	})
}

func helper() {}

func Example() {}

func BenchmarkA(b *testing.B) {}

func FuzzÉ(f *testing.F) {}

func TestMain(m *testing.M) {}

func Testing() {}

func (a A) TestMethod(t *testing.T) {}
";

fn open(folder: &Path, name: &str, text: &str) -> Call {
    let path = folder.join(name);
    fs::write(&path, text).unwrap();
    Call::Open { path: path.to_str().unwrap().into() }
}

fn allow(program: &str) -> Call {
    allow_for("go", program)
}

fn allow_for(plugin: &str, program: &str) -> Call {
    Call::Allow { plugin: plugin.into(), programs: vec![program.into()] }
}

/// The position after the first place with a text.
fn after(text: &str, part: &str) -> usize {
    let byte = text.find(part).unwrap() + part.len();
    text[..byte].chars().count()
}

/// The answers to the questions about tests, after all other calls.
fn ask(
    data: &Path,
    mut calls: Vec<Call>,
    positions: &[Option<usize>],
) -> Vec<Result<Answer, Problem>> {
    let first = calls.len() as u64 + 1;
    calls.extend(positions.iter().map(|&position| Call::Test { file: FILE, position }));
    let said = talk(data, calls);
    let mut replies: Vec<_> = said
        .into_iter()
        .filter_map(|message| match message {
            FromHost::Reply(Reply { id, result }) if id >= first => Some((id, result)),
            _ => None,
        })
        .collect();
    replies.sort_by_key(|(id, _)| *id);
    assert!(replies.iter().map(|(id, _)| *id).eq(first..first + positions.len() as u64));
    replies.into_iter().map(|(_, result)| result).collect()
}

fn command(words: &[&str]) -> Answer {
    Answer::Command(words.iter().map(|&word| word.to_owned()).collect())
}

fn no_test() -> Problem {
    Problem::System("No test at the cursor".into())
}

fn one(name: &str) -> Answer {
    command(&["go", "test", "-v", "-run", &format!("^{name}$")])
}

fn with_go(folder: &Path, text: &str) -> Vec<Call> {
    let mut calls = bring(&go()).to_vec();
    calls.extend([open(folder, "a_test.go", text), allow("go"), trust(folder)]);
    calls
}

#[test]
fn a_go_test_is_found_around_the_cursor() {
    let data = tempfile::tempdir().unwrap();
    let places = [
        ("t.Log(", Ok(one("TestOne"))),
        ("func TestO", Ok(one("TestOne"))),
        ("\t})\n}", Ok(one("TestOne"))),
        ("func Exam", Ok(one("Example"))),
        ("func FuzzÉ(", Ok(one("FuzzÉ"))),
        ("package", Err(no_test())),
        ("func hel", Err(no_test())),
        ("func Bench", Err(no_test())),
        ("func TestMa", Err(no_test())),
        ("func Testi", Err(no_test())),
        ("TestMethod", Err(no_test())),
    ];
    let positions: Vec<_> = places.iter().map(|(part, _)| Some(after(TEXT, part))).collect();
    let answers = ask(data.path(), with_go(data.path(), TEXT), &positions);
    for ((part, expected), answer) in places.iter().zip(&answers) {
        assert_eq!(answer, expected, "{part:?}");
    }
}

const CODE: &str = "\
def test_one():
    def test_inner():
        pass

    assert 1  # é


@fixture
def one():
    pass


@mark
async def test_two(a):
    pass


class TestA:
    size = 1

    def test_first(self):
        pass

    @staticmethod
    def test_second():
        pass

    def other(self):
        pass

    class TestB:
        def test_deep(self):
            pass


class Plain(unittest.TestCase):
    def test_plain(self):
        pass


class TestBoth(TestCase):
    pass


class Other:
    def test_no(self):
        pass
";

fn with_python(folder: &Path) -> Vec<Call> {
    let mut calls = bring(&python()).to_vec();
    calls.extend([open(folder, "test_a.py", CODE), allow_for("python", "pytest"), trust(folder)]);
    calls
}

#[test]
fn a_python_test_is_found_with_its_classes() {
    let data = tempfile::tempdir().unwrap();
    let places = [
        ("def test_o", Some("test_one")),
        ("def test_in", Some("test_one")),
        ("assert 1", Some("test_one")),
        ("@fix", None),
        ("def on", None),
        ("@ma", Some("test_two")),
        ("test_two(a):\n    pa", Some("test_two")),
        ("size", Some("TestA")),
        ("test_first(self)", Some("TestA::test_first")),
        ("@static", Some("TestA::test_second")),
        ("def oth", Some("TestA")),
        ("class TestB", Some("TestA::TestB")),
        ("def test_de", Some("TestA::TestB::test_deep")),
        ("class Pl", Some("Plain")),
        ("def test_pl", Some("Plain::test_plain")),
        ("class TestBo", Some("TestBoth")),
        ("class Oth", None),
        ("def test_no", None),
    ];
    let positions: Vec<_> = places.iter().map(|(part, _)| Some(after(CODE, part))).collect();
    let answers = ask(data.path(), with_python(data.path()), &positions);
    for ((part, name), answer) in places.iter().zip(&answers) {
        let run = |name| command(&["pytest", "-v", &format!("test_a.py::{name}")]);
        assert_eq!(*answer, name.map(run).ok_or_else(no_test), "{part:?}");
    }
}

#[test]
fn the_tests_run_in_the_environment_of_the_project() {
    let data = tempfile::tempdir().unwrap();
    let programs = environment(&dunce::canonicalize(data.path()).unwrap().join(".venv"));
    let all = |program: &str| [Ok(command(&[program, "."]))];
    assert_eq!(ask(data.path(), with_python(data.path()), &[None]), all("pytest"));
    let own = programs.join(if cfg!(windows) { "pytest.exe" } else { "pytest" });
    fs::write(&own, "").unwrap();
    assert_eq!(ask(data.path(), with_python(data.path()), &[None]), all(own.to_str().unwrap()));
}

#[test]
fn all_tests_of_a_go_package_need_no_test_at_the_cursor() {
    let data = tempfile::tempdir().unwrap();
    let answers = ask(data.path(), with_go(data.path(), "package a\n"), &[None]);
    assert_eq!(answers, [Ok(command(&["go", "test"]))]);
}

#[test]
fn a_test_is_found_in_the_text_after_an_edit() {
    let data = tempfile::tempdir().unwrap();
    let mut calls = with_go(data.path(), "package a\n");
    let edit = |at: usize, text: &str| {
        let change = Change::new(vec![Edit::new(at..at, text)]).unwrap();
        Call::Edit { file: FILE, change }
    };
    calls.push(edit(10, "func TestA(t *testing.T) {}\n"));
    calls.push(Call::Test { file: FILE, position: Some(12) });
    calls.push(edit(0, "// A long line before the package\n"));
    let positions = [Some(12), Some(12 + 34)];
    assert_eq!(ask(data.path(), calls, &positions), [Err(no_test()), Ok(one("TestA"))]);
}

#[test]
fn the_program_for_tests_needs_a_yes_of_its_own() {
    let data = tempfile::tempdir().unwrap();
    let mut calls = bring(&go()).to_vec();
    calls.extend([open(data.path(), "a_test.go", TEXT), allow("sh")]);
    let not_allowed = Err(Problem::NotAllowed {
        plugin: "go".into(),
        name: "Go".into(),
        programs: vec!["go".into()],
    });
    let answers = ask(data.path(), calls.clone(), &[None, Some(after(TEXT, "TestO"))]);
    assert_eq!(answers, [not_allowed.clone(), not_allowed]);
    calls.extend([allow("go"), trust(data.path())]);
    assert_eq!(ask(data.path(), calls, &[None]), [Ok(command(&["go", "test"]))]);
}

#[test]
fn a_test_runs_only_in_a_project_with_trust() {
    let data = tempfile::tempdir().unwrap();
    let top = dunce::canonicalize(data.path()).unwrap();
    let mut calls = bring(&go()).to_vec();
    calls.extend([open(data.path(), "a_test.go", TEXT), allow("go")]);
    for has_subfolders in [false, true] {
        if has_subfolders {
            fs::write(data.path().join("go.mod"), "module a\n").unwrap();
        }
        let project = Project { folder: top.to_str().unwrap().into(), has_subfolders };
        let expected = Err(Problem::NotTrusted { project: project.clone(), program: "go".into() });
        assert_eq!(ask(data.path(), calls.clone(), &[None]), [expected]);
        let mut calls = calls.clone();
        calls.push(Call::Trust { project });
        assert_eq!(ask(data.path(), calls, &[None]), [Ok(command(&["go", "test"]))]);
    }
}

#[test]
fn a_file_without_test_commands_says_so() {
    let data = tempfile::tempdir().unwrap();
    let none = Err(Problem::System("No plugin defines a test command for this file".into()));
    for name in ["a.rs", "a.txt"] {
        let mut calls = bring(&rust()).to_vec();
        calls.push(open(data.path(), name, "#[test]\nfn a() {}\n"));
        assert_eq!(ask(data.path(), calls, &[None, Some(0)]), [none.clone(), none.clone()]);
    }
    let unknown = ask(data.path(), Vec::new(), &[None]);
    assert_eq!(unknown, [Err(Problem::UnknownFile)]);
}
