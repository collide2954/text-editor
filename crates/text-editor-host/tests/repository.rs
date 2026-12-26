//! What a real host tells about the changes in a repository, and what it does with them.
#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

#[path = "repository/arrange.rs"]
mod arrange;
#[path = "repository/branches.rs"]
mod branches;
#[path = "repository/commit.rs"]
mod commit;
#[path = "repository/log.rs"]
mod log;
#[path = "repository/look.rs"]
mod look;
#[path = "repository/losses.rs"]
mod losses;
#[path = "repository/remote.rs"]
mod remote;
mod shared;
#[path = "repository/stash.rs"]
mod stash;
#[path = "repository/stopped.rs"]
mod stopped;
#[path = "repository/undo.rs"]
mod undo;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use tempfile::TempDir;
use text_editor_protocol::{
    Answer, Area, Call, ChangedFile, HunkLineKind, Problem, Reply, Repository, Request,
};
use text_editor_window::{Connection, News};

const LONG: Duration = Duration::from_secs(20);

/// A host and a repository that the user trusts.
struct Session {
    folder: TempDir,
    data: TempDir,
    connection: Connection,
    news: Receiver<News>,
    next: u64,
}

fn run(folder: &Path, arguments: &[&str]) -> String {
    let output = Command::new("git").arg("-C").arg(folder).args(arguments).output().unwrap();
    assert!(output.status.success(), "{arguments:?}: {output:?}");
    String::from_utf8_lossy(&output.stdout).into_owned()
}

impl Session {
    /// Creates a repository without a commit.
    fn empty() -> Self {
        let mut session = Self::without_trust();
        session.ask(shared::trust(session.folder.path())).unwrap();
        session
    }

    fn without_trust() -> Self {
        Self::with(Command::new(shared::HOST))
    }

    fn with(mut host: Command) -> Self {
        let folder = tempfile::tempdir().unwrap();
        for line in [
            "init --quiet -b main",
            "config user.name Test",
            "config user.email test@example.com",
            "config commit.gpgsign false",
            "config core.autocrlf false",
        ] {
            run(folder.path(), &line.split(' ').collect::<Vec<_>>());
        }
        let (sender, news) = channel();
        let data = tempfile::tempdir().unwrap();
        host.env("TEXT_EDITOR_DATA", data.path()).env("TEXT_EDITOR_BIN", data.path().join("bin"));
        let connection = Connection::start(
            || Ok(host),
            move |news| {
                let _ = sender.send(news);
            },
        );
        Self { folder, data, connection, news, next: 1 }
    }

    /// Creates a repository with some committed files.
    fn new(files: &[(&str, &str)]) -> Self {
        let session = Self::empty();
        session.commit(files);
        session
    }

    fn commit(&self, files: &[(&str, &str)]) {
        for (name, text) in files {
            self.write(name, text);
        }
        self.git(&["add", "--all"]);
        self.git(&["commit", "--quiet", "--allow-empty", "-m", "Start"]);
    }

    fn path(&self, name: &str) -> PathBuf {
        self.folder.path().join(name)
    }

    fn write(&self, name: &str, text: impl AsRef<[u8]>) {
        let path = self.path(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn read(&self, name: &str) -> String {
        fs::read_to_string(self.path(name)).unwrap()
    }

    fn git(&self, arguments: &[&str]) -> String {
        run(self.folder.path(), arguments)
    }

    /// The staged text of a file.
    fn staged(&self, name: &str) -> String {
        self.git(&["show", &format!(":{name}")])
    }

    /// The short state of all files, as Git tells it.
    fn status(&self) -> String {
        self.git(&["-c", "core.quotePath=false", "status", "--short"]).trim_end().to_owned()
    }

    fn ask(&mut self, call: Call) -> Result<Answer, Problem> {
        let id = self.next;
        self.connection.send(Request { id, call });
        self.next += 1;
        self.wait_for(id)
    }

    /// The answer to a request.
    fn wait_for(&mut self, wanted: u64) -> Result<Answer, Problem> {
        loop {
            if let News::Reply(Reply { id, result }) = self.news.recv_timeout(LONG).unwrap()
                && id == wanted
            {
                return result;
            }
        }
    }

    fn folder(&self) -> String {
        self.folder.path().to_str().unwrap().to_owned()
    }

    fn look(&mut self, open: &[(Area, &str)]) -> Repository {
        let open = open.iter().map(|(area, path)| (*area, (*path).to_owned())).collect();
        let answer = self.ask(Call::Repository { folder: self.folder(), open });
        let Ok(Answer::Repository(repository)) = answer else { panic!("{answer:?}") };
        *repository
    }

    /// The state of one file with its diff.
    fn file(&mut self, area: Area, path: &str) -> ChangedFile {
        let files = self.look(&[(area, path)]).files;
        files.into_iter().find(|file| (file.area, file.path.as_str()) == (area, path)).unwrap()
    }
}

/// The lines of a diff with their signs.
fn lines(file: &ChangedFile) -> Vec<&str> {
    let hunks = file.diff.iter().flat_map(|diff| &diff.hunks);
    hunks.flat_map(|hunk| &hunk.lines).map(|line| line.text.as_str()).collect()
}

/// The indexes of the changed lines with these texts.
fn indexes(file: &ChangedFile, wanted: &[&str]) -> Vec<usize> {
    let hunks = file.diff.iter().flat_map(|diff| &diff.hunks);
    let lines = hunks.flat_map(|hunk| &hunk.lines).enumerate();
    let lines = lines.filter(|(_, line)| line.kind != HunkLineKind::Kept);
    let found: Vec<_> = lines
        .filter(|(_, line)| wanted.contains(&line.text.as_str()))
        .map(|(index, _)| index)
        .collect();
    assert_eq!(found.len(), wanted.len(), "{:?}", self::lines(file));
    found
}

/// Makes a file executable, or adds a program that the repository can start.
fn write_program(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }
}
