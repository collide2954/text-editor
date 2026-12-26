//! The commits of a branch, and one commit with its changes.

use std::process::Command;

use text_editor_protocol::{
    Answer, ChangeState, ChangedFile, Commit, Committer, GitStep, Log, Problem, WholeCommit,
};

use super::remote::Pair;
use super::{Session, lines, run};

impl Session {
    fn last_commits(&mut self, count: usize) -> Log {
        let answer = self.step(GitStep::Log { count });
        let Ok(Answer::Log(log)) = answer else { panic!("{answer:?}") };
        *log
    }

    fn show(&mut self, name: &str) -> WholeCommit {
        let id = self.id(name);
        let answer = self.step(GitStep::Show { id });
        let Ok(Answer::Commit(commit)) = answer else { panic!("{answer:?}") };
        *commit
    }

    /// Commits all files as another author at a known time.
    fn commit_by(&self, author: &str, message: &str) {
        self.git(&["add", "--all"]);
        let output = Command::new("git")
            .arg("-C")
            .arg(self.folder.path())
            .args(["commit", "--quiet", "--allow-empty", "--author", author, "-m", message])
            .env("GIT_AUTHOR_DATE", "2026-01-02T03:04:05Z")
            .env("GIT_COMMITTER_DATE", "2026-01-03T03:04:05Z")
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
    }
}

fn titles(commits: &[Commit]) -> Vec<&str> {
    commits.iter().map(|commit| commit.title.as_str()).collect()
}

fn states(files: &[ChangedFile]) -> Vec<(&str, &ChangeState)> {
    files.iter().map(|file| (file.path.as_str(), &file.state)).collect()
}

#[test]
fn the_log_has_the_last_commits_with_their_names() {
    let mut session = Session::empty();
    let folder = session.last_commits(10).folder;
    let none = Log { folder: folder.clone(), branch: Some("main".into()), ..Log::default() };
    assert_eq!(session.last_commits(10), none);

    session.commit_by("Zoë Ä <zoe@example.com>", "Erste Änderung, \"a\"\n\nMore text");
    session.commit_file("a", "1\n");
    session.git(&["tag", "v1"]);
    session.git(&["tag", "-a", "-m", "Two", "v2"]);
    session.git(&["branch", "topic/new"]);
    session.git(&["update-ref", "refs/remotes/origin/main", "HEAD~1"]);
    session.git(&["symbolic-ref", "refs/remotes/origin/HEAD", "refs/remotes/origin/main"]);
    let log = session.last_commits(2);
    assert_eq!((&log.folder, log.has_more), (&folder, false));
    let first = Commit {
        id: session.id("HEAD~1"),
        short: session.git(&["rev-parse", "--short", "HEAD~1"]).trim().into(),
        title: "Erste Änderung, \"a\"".into(),
        author: "Zoë Ä".into(),
        time: 1_767_323_045,
        names: vec!["origin/main".into()],
    };
    assert_eq!(log.commits[1], first);
    let mut names = log.commits[0].names.clone();
    names.sort();
    assert_eq!(names, ["main", "topic/new", "v1", "v2"]);
    let log = session.last_commits(1);
    assert_eq!((titles(&log.commits), log.has_more), (vec!["Change a"], true));

    // The log does not need a branch.
    session.git(&["checkout", "--quiet", "--detach", "HEAD~1"]);
    let log = session.last_commits(9);
    assert_eq!((log.branch, titles(&log.commits)), (None, vec!["Erste Änderung, \"a\""]));
}

#[test]
fn a_commit_has_its_message_and_its_changes() {
    let mut session = Session::empty();
    session.write("a b/ä.txt", "one\ntwo\nthree\nfour\n");
    session.write("old", "x\n");
    session.write("picture", b"\0\x01");
    session.commit_by("A <a@example.com>", "First");
    session.git(&["mv", "a b/ä.txt", "new name"]);
    session.write("new name", "one\n2\nthree\nfour\n");
    session.git(&["rm", "--quiet", "old"]);
    session.write("picture", b"\0\x02");
    session.write("last", "no end");
    session.commit_by("B <b@example.com>", "Second\n\nWhy it is\nthis way\n\n\n");

    let commit = session.show("HEAD");
    assert_eq!(commit.message, "Second\n\nWhy it is\nthis way");
    assert_eq!((commit.commit.title.as_str(), commit.commit.time), ("Second", 1_767_323_045));
    assert_eq!((commit.commit.author.as_str(), commit.mail.as_str()), ("B", "b@example.com"));
    let (name, mail) = ("Test".into(), "test@example.com".into());
    assert_eq!(commit.committer, Some(Committer { name, mail, time: 1_767_409_445 }));
    assert_eq!(commit.parents, [session.last_commits(2).commits[1].short.clone()]);
    let renamed = ChangeState::Renamed { from: "a b/ä.txt".into() };
    let changes = [
        ("last", &ChangeState::New),
        ("new name", &renamed),
        ("old", &ChangeState::Deleted),
        ("picture", &ChangeState::Modified),
    ];
    assert_eq!(states(&commit.files), changes);
    assert_eq!(lines(&commit.files[0]), ["+no end", "\\ No newline at end of file"]);
    assert_eq!(lines(&commit.files[1]), [" one", "-two", "+2", " three", " four"]);
    assert_eq!(commit.files[3].diff.as_ref().unwrap().notes, ["A binary file"]);

    // The first commit adds all of its files.
    let first = session.show("HEAD~1");
    assert_eq!((first.parents.len(), first.files.len()), (0, 3));
    assert!(first.files.iter().all(|file| file.state == ChangeState::New));
    // The changes in the working tree do not belong to a commit.
    session.write("last", "other\n");
    assert_eq!(session.show("HEAD"), commit);
}

#[test]
fn a_merge_shows_only_its_own_changes() {
    let long = |first: &str, last: &str| format!("{first}\n{}{last}\n", "line\n".repeat(20));
    let mut session = Session::new(&[("a", &long("1", "2")), ("both ä", "1\n2\n3\n")]);
    session.git(&["switch", "--quiet", "--create", "topic"]);
    session.write("a", long("one", "2"));
    session.git(&["add", "a"]);
    session.commit_file("both ä", "1\ntopic\n3\n");
    session.git(&["switch", "--quiet", "main"]);
    session.write("a", long("1", "two"));
    session.git(&["add", "a"]);
    session.commit_file("both ä", "1\nmain\n3\n");
    let merge = Command::new("git")
        .arg("-C")
        .arg(session.folder.path())
        .args(["merge", "--quiet", "topic"])
        .output()
        .unwrap();
    assert!(!merge.status.success());
    session.write("both ä", "1\nboth\n3\n");
    session.write("own", "x\n");
    session.git(&["add", "--all"]);
    session.git(&["commit", "--quiet", "-m", "Merge topic"]);
    let commit = session.show("HEAD");
    assert_eq!(commit.parents.len(), 2);
    let changes = [("both ä", &ChangeState::Modified), ("own", &ChangeState::New)];
    assert_eq!(states(&commit.files), changes);
    assert_eq!(lines(&commit.files[0]), ["  1", "- main", " -topic", "++both", "  3"]);

    // Without a conflict, a merge has no changes of its own.
    session.git(&["switch", "--quiet", "topic"]);
    session.commit_file("more", "1\n");
    session.git(&["switch", "--quiet", "main"]);
    session.git(&["merge", "--quiet", "--no-ff", "-m", "Again", "topic"]);
    assert_eq!(session.show("HEAD").files, []);
}

#[test]
fn only_a_hash_names_a_commit() {
    let mut session = Session::new(&[("a", "1\n")]);
    for id in ["HEAD", "--all", "", "zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz"] {
        let answer = session.step(GitStep::Show { id: id.into() });
        assert_eq!(answer, Err(Problem::BadChange), "{id}");
    }
    let answer = session.step(GitStep::Show { id: "1".repeat(40) });
    assert_eq!(answer, Err(Problem::Outdated));
}

#[test]
fn the_view_has_the_commits_that_only_one_side_has() {
    let mut session = Session::new(&[("a", "1\n")]);
    let repository = session.look(&[]);
    assert_eq!((repository.unpushed, repository.unpulled), (Vec::new(), Vec::new()));

    let mut pair = Pair::new(&[("a", "1\n")]);
    let repository = pair.session.look(&[]);
    assert_eq!((repository.unpushed, repository.unpulled), (Vec::new(), Vec::new()));
    pair.session.commit_file("b", "1\n");
    pair.session.commit_file("c", "1\n");
    pair.other_pushes("d", "1\n", "main");
    pair.session.git(&["fetch", "--quiet"]);
    let repository = pair.session.look(&[]);
    assert_eq!(titles(&repository.unpushed), ["Change c", "Change b"]);
    assert_eq!(repository.unpushed[0].names, ["main"]);
    assert_eq!(titles(&repository.unpulled), ["Other d"]);
    assert_eq!(repository.unpulled[0].id, pair.on_server("main"));

    // The branch on the server is gone.
    run(pair.server.path(), &["branch", "--quiet", "--move", "main", "old"]);
    pair.session.git(&["fetch", "--quiet", "--prune"]);
    assert_eq!(pair.session.look(&[]).unpushed, []);
}
