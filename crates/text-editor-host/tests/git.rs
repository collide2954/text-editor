//! What a real host tells about files and their repositories.
#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use tempfile::TempDir;
use text_editor_protocol::{Call, Difference, Event, FileId, Request};
use text_editor_text::{Change, Edit};
use text_editor_window::{Connection, News};

const LONG: Duration = Duration::from_secs(20);
const FILE: FileId = FileId(0);

struct Session {
    folder: TempDir,
    connection: Connection,
    news: Receiver<News>,
    next: u64,
}

fn git(folder: &Path, arguments: &[&str]) -> String {
    let output = Command::new("git").arg("-C").arg(folder).args(arguments).output().unwrap();
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

/// A repository with one committed file.
fn repository(text: &str) -> TempDir {
    let folder = tempfile::tempdir().unwrap();
    fs::write(folder.path().join("a.txt"), text).unwrap();
    for line in [
        "init --quiet -b main",
        "config user.name Test",
        "config user.email test@example.com",
        "config commit.gpgsign false",
        "config core.autocrlf false",
        "add a.txt",
        "commit --quiet -m Start",
    ] {
        git(folder.path(), &line.split(' ').collect::<Vec<_>>());
    }
    folder
}

impl Session {
    /// Opens the file `a.txt` of a folder.
    fn open(folder: TempDir) -> Self {
        Self::open_with(folder, Command::new(env!("CARGO_BIN_EXE_text-editor-host")))
    }

    fn open_with(folder: TempDir, host: Command) -> Self {
        let (sender, news) = channel();
        let connection = Connection::start(
            || Ok(host),
            move |news| {
                let _ = sender.send(news);
            },
        );
        let path = folder.path().join("a.txt").to_str().unwrap().into();
        let mut session = Self { folder, connection, news, next: 1 };
        session.send(Call::Open { path });
        session
    }

    fn send(&mut self, call: Call) {
        self.connection.send(Request { id: self.next, call });
        self.next += 1;
    }

    /// The next event of a kind.
    fn event<T>(&self, wanted: impl Fn(Event) -> Option<T>) -> T {
        loop {
            if let News::Event(event) = self.news.recv_timeout(LONG).unwrap()
                && let Some(found) = wanted(event)
            {
                return found;
            }
        }
    }

    fn branch(&self) -> Option<String> {
        self.branch_of(FILE)
    }

    fn branch_of(&self, wanted: FileId) -> Option<String> {
        self.event(|event| match event {
            Event::Branch { file, branch } => (file == wanted).then_some(branch),
            _ => None,
        })
    }

    /// The line ends of Windows, and no right to write.
    fn kept(&self) -> (bool, bool) {
        self.event(|event| match event {
            Event::Kept { file: FILE, has_windows_line_ends, is_read_only } => {
                Some((has_windows_line_ends, is_read_only))
            }
            _ => None,
        })
    }

    /// The next differences after some edits.
    fn differences(&self, wanted: u64) -> Vec<Difference> {
        self.event(|event| match event {
            Event::Differences { file: FILE, edits, differences } => {
                (edits == wanted).then_some(differences)
            }
            _ => None,
        })
    }

    fn insert(&mut self, position: usize, text: &str) {
        let change = Change::new(vec![Edit::new(position..position, text)]).unwrap();
        self.send(Call::Edit { file: FILE, change });
    }

    fn git(&self, line: &str) {
        git(self.folder.path(), &line.split(' ').collect::<Vec<_>>());
    }
}

#[test]
fn the_branch_is_told_and_renewed() {
    let mut session = Session::open(repository("one\n"));
    assert_eq!(session.branch().as_deref(), Some("main"));
    session.git("checkout --quiet -b other");
    session.send(Call::Look);
    assert_eq!(session.branch().as_deref(), Some("other"));
    session.git("checkout --quiet main");
    session.send(Call::Save { file: FILE, overwrite: true });
    assert_eq!(session.branch().as_deref(), Some("main"));
    session.git("checkout --quiet other");
    session.send(Call::Stage { file: FILE });
    assert_eq!(session.branch().as_deref(), Some("other"));
}

#[test]
fn unsaved_changes_are_compared_with_the_staged_text() {
    // The line ends of Windows on the disk are no difference.
    let folder = repository("one\ntwo\n");
    fs::write(folder.path().join("a.txt"), "one\r\ntwo\r\n").unwrap();
    let mut session = Session::open(folder);
    assert_eq!(session.differences(0), []);
    session.insert(4, "new\n");
    assert_eq!(session.differences(1), [Difference { lines: 1..2, removed: 0 }]);
    session.send(Call::Save { file: FILE, overwrite: true });
    session.insert(0, "x");
    let two = Difference { lines: 0..2, removed: 1 };
    assert_eq!(session.differences(2), [two]);
    session.send(Call::Stage { file: FILE });
    assert_eq!(session.differences(2), [Difference { lines: 0..1, removed: 1 }]);
}

#[test]
fn a_file_that_leaves_git_has_no_differences() {
    let mut session = Session::open(repository("one\n"));
    session.insert(0, "x");
    assert_eq!(session.differences(1).len(), 1);
    session.git("rm --quiet --cached a.txt");
    session.send(Call::Look);
    assert_eq!(session.differences(1), []);
}

#[test]
fn a_commit_without_a_branch_has_its_number() {
    let folder = repository("one\n");
    git(folder.path(), &["checkout", "--quiet", "--detach"]);
    let branch = Session::open(folder).branch().unwrap();
    assert!(branch.len() >= 7 && branch.chars().all(|digit| digit.is_ascii_hexdigit()));
}

#[test]
fn a_commit_is_told_to_the_other_files_too() {
    let folder = repository("one\n");
    let other = folder.path().join("b.txt");
    fs::write(&other, "").unwrap();
    git(folder.path(), &["checkout", "--quiet", "--detach"]);
    let mut session = Session::open(folder);
    session.send(Call::Open { path: other.to_str().unwrap().into() });
    let old = session.branch_of(FileId(1));
    session.git("add b.txt");
    session.send(Call::Commit { file: FILE, message: "Two".into() });
    assert_ne!(session.branch_of(FileId(1)), old);
}

#[test]
fn a_file_without_a_repository_has_no_branch() {
    let folder = tempfile::tempdir().unwrap();
    fs::write(folder.path().join("a.txt"), "").unwrap();
    assert_eq!(Session::open(folder).branch(), None);
}

#[test]
fn line_ends_and_missing_rights_are_told() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("a.txt");
    fs::write(&path, "one\r\ntwo\r\n").unwrap();
    let mut session = Session::open(folder);
    assert_eq!(session.kept(), (true, false));
    let old = fs::metadata(&path).unwrap().permissions();
    let mut new = old.clone();
    new.set_readonly(true);
    fs::set_permissions(&path, new).unwrap();
    session.send(Call::Look);
    let kept = session.kept();
    fs::set_permissions(&path, old).unwrap();
    assert_eq!(kept, (true, true));
}

#[test]
fn a_file_is_staged_alone() {
    let folder = repository("one\n");
    // The name of the last one is a pattern that fits the others.
    for name in ["a.txt", "b.txt", "[ab].txt"] {
        fs::write(folder.path().join(name), "new\n").unwrap();
    }
    let mut session = Session::open(folder);
    let path = session.folder.path().join("[ab].txt");
    session.send(Call::Open { path: path.to_str().unwrap().into() });
    session.branch_of(FileId(1));
    session.send(Call::Stage { file: FileId(1) });
    session.branch_of(FileId(1));
    let mut list = Command::new("git");
    list.arg("-C").arg(session.folder.path()).args(["diff", "--cached", "--name-only"]);
    assert_eq!(String::from_utf8(list.output().unwrap().stdout).unwrap(), "[ab].txt\n");
}

/// Such as the one that Git gives its editor for the message of a commit.
#[test]
fn the_index_of_another_repository_stays() {
    let other = repository("other\n");
    let index = other.path().join(".git/index");
    let old = fs::read(&index).unwrap();
    let mut host = Command::new(env!("CARGO_BIN_EXE_text-editor-host"));
    host.env("GIT_INDEX_FILE", &index);
    let mut session = Session::open_with(repository("one\n"), host);
    session.insert(0, "x");
    session.send(Call::Save { file: FILE, overwrite: true });
    assert_eq!(session.differences(1), [Difference { lines: 0..1, removed: 1 }]);
    session.send(Call::Stage { file: FILE });
    assert_eq!(session.differences(1), []);
    assert!(fs::read(&index).unwrap() == old);
}

/// In a linked folder of a repository, Git tells its editor the repository and the author too.
#[test]
fn a_commit_goes_to_the_repository_of_its_file() {
    let other = repository("other\n");
    let own = Command::new("git").arg("--exec-path").output().unwrap().stdout;
    let mut host = Command::new(env!("CARGO_BIN_EXE_text-editor-host"));
    host.env("GIT_EXEC_PATH", String::from_utf8(own).unwrap().trim());
    host.env("GIT_DIR", other.path().join(".git")).env("GIT_AUTHOR_NAME", "Other");
    let mut session = Session::open_with(repository("one\n"), host);
    session.insert(0, "x");
    session.send(Call::Save { file: FILE, overwrite: true });
    assert_eq!(session.differences(1), [Difference { lines: 0..1, removed: 1 }]);
    session.send(Call::Stage { file: FILE });
    assert_eq!(session.differences(1), []);
    session.send(Call::Commit { file: FILE, message: "Two".into() });
    let is_answer = |news| matches!(news, News::Reply(reply) if reply.id == session.next - 1);
    while !is_answer(session.news.recv_timeout(LONG).unwrap()) {}
    let last = ["log", "-1", "--format=%an %s"];
    assert_eq!(git(session.folder.path(), &last), "Test Two");
    assert_eq!(git(other.path(), &last), "Test Start");
}

#[test]
fn a_look_starts_no_program_of_the_repository() {
    let folder = repository("one\n");
    git(folder.path(), &["config", "core.fsmonitor", "echo ran > ran.txt #"]);
    let session = Session::open(folder);
    session.branch();
    assert!(!session.folder.path().join("ran.txt").exists());
}

/// Such as Git LFS, which `git lfs install --local` sets for one repository again.
#[test]
fn a_look_at_a_folder_runs_the_filters_of_the_user() {
    let folder = repository("one\n");
    let path = folder.path().join("a.txt");
    let settings = folder.path().join("settings");
    let write = "echo user >> user.txt; cat";
    fs::write(&settings, format!("[filter \"a\"]\n\tclean = \"{write}\"\n")).unwrap();
    git(folder.path(), &["config", "filter.a.clean", "echo ran >> ran.txt; cat"]);
    fs::write(folder.path().join(".gitattributes"), "a.txt filter=a\n").unwrap();
    // Git compares the contents only if the size is the same.
    fs::write(path, "two\n").unwrap();
    let mut host = Command::new(env!("CARGO_BIN_EXE_text-editor-host"));
    host.env("GIT_CONFIG_GLOBAL", settings);
    let mut session = Session::open_with(folder, host);
    let here = session.folder.path().to_str().unwrap().to_owned();
    session.send(Call::Standings { folder: here });
    let is_answer = |news| matches!(news, News::Reply(reply) if reply.id == session.next - 1);
    while !is_answer(session.news.recv_timeout(LONG).unwrap()) {}
    assert!(session.folder.path().join("user.txt").exists());
    assert!(!session.folder.path().join("ran.txt").exists());
}

/// A clone can leave texts out until something needs them.
#[test]
fn a_look_asks_no_server_for_a_text() {
    let folder = repository("one\n");
    for (name, value) in [
        ("core.repositoryFormatVersion", "1"),
        ("extensions.partialClone", "origin"),
        ("remote.origin.promisor", "true"),
        ("remote.origin.url", "ssh://example.invalid/a"),
        ("core.sshCommand", "echo ran > ran.txt #"),
    ] {
        git(folder.path(), &["config", name, value]);
    }
    // The number of the text "one" and its line end.
    let text = folder.path().join(".git/objects/56/26abf0f72e58d7a153368ba57db4c673c0e171");
    let mut session = Session::open({
        let mut rights = fs::metadata(&text).unwrap().permissions();
        #[expect(clippy::permissions_set_readonly_false, reason = "the file goes away")]
        rights.set_readonly(false);
        fs::set_permissions(&text, rights).unwrap();
        fs::remove_file(&text).unwrap();
        folder
    });
    session.branch();
    session.send(Call::Look);
    session.branch();
    assert!(!session.folder.path().join("ran.txt").exists());
}
