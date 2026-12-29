//! Push, fetch and pull with a repository in another folder as the server.

use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

use tempfile::TempDir;
use text_editor_protocol::{
    Answer, Call, Combination, Combine, Combined, GitStep, Problem, Push, RemoteBranch, Remotes,
    Request, Target,
};
#[cfg(unix)]
use text_editor_window::News;

use super::{Session, run, shared, write_program};

/// A repository with a server, and another one that pushes to the same server.
pub struct Pair {
    pub session: Session,
    pub server: TempDir,
    pub other: TempDir,
}

fn on_origin(branch: &str) -> RemoteBranch {
    RemoteBranch { remote: "origin".into(), branch: branch.into() }
}

fn reason(result: Result<Answer, Problem>) -> String {
    match result {
        Err(Problem::GitFailed { reason, is_clear: true, .. } | Problem::System(reason)) => reason,
        other => panic!("{other:?}"),
    }
}

impl Session {
    pub fn step(&mut self, step: GitStep) -> Result<Answer, Problem> {
        self.ask(Call::Git { folder: self.folder(), step })
    }

    fn remotes(&mut self) -> Remotes {
        let answer = self.step(GitStep::Remotes);
        let Ok(Answer::Remotes(remotes)) = answer else { panic!("{answer:?}") };
        *remotes
    }

    pub fn id(&self, name: &str) -> String {
        self.git(&["rev-parse", name]).trim().to_owned()
    }

    /// A push of the current branch.
    fn push_to(&self, branch: &str) -> Push {
        let current = self.git(&["symbolic-ref", "--short", "HEAD"]).trim().to_owned();
        let (commit, to) = (self.id("HEAD"), on_origin(branch));
        Push { branch: current, commit, to, sets_upstream: false, replaces: None }
    }

    /// Fetches a branch and adds its commits to the current one.
    pub fn pull(&mut self, branch: &str, how: Option<Combine>) -> Result<Combined, Problem> {
        let answer = self.step(GitStep::FetchBranch(on_origin(branch)))?;
        let Answer::Fetched { commit: Some(other), .. } = answer else { panic!("{answer:?}") };
        let current = self.git(&["symbolic-ref", "--short", "HEAD"]).trim().to_owned();
        let commit = Some(self.id("HEAD"));
        let from = format!("origin/{branch}");
        let own = Combination { branch: current, commit, from, other, how };
        match self.step(GitStep::Combine(own))? {
            Answer::Combined(combined) => Ok(combined),
            other => panic!("{other:?}"),
        }
    }

    pub fn commit_file(&self, name: &str, text: &str) {
        self.write(name, text);
        self.git(&["add", "--force", name]);
        self.git(&["commit", "--quiet", "-m", &format!("Change {name}")]);
    }
}

impl Pair {
    /// Both repositories have the same commit on `main`, which follows `origin/main`.
    pub fn new(files: &[(&str, &str)]) -> Self {
        let pair = Self::with(Session::new(files));
        pair.session.git(&["push", "--quiet", "--set-upstream", "origin", "main"]);
        run(pair.other.path(), &["pull", "--quiet", "origin", "main"]);
        pair
    }

    /// The server is empty.
    fn with(session: Session) -> Self {
        let server = tempfile::tempdir().unwrap();
        run(server.path(), &["init", "--quiet", "--bare", "-b", "main"]);
        let other = tempfile::tempdir().unwrap();
        run(other.path(), &["init", "--quiet", "-b", "main"]);
        for line in ["user.name Other", "user.email other@example.com", "commit.gpgsign false"] {
            let (name, value) = line.split_once(' ').unwrap();
            run(other.path(), &["config", name, value]);
        }
        for folder in [server.path(), other.path()] {
            // Git for Windows changes line ends by default.
            run(folder, &["config", "core.autocrlf", "false"]);
        }
        let address = server.path().to_str().unwrap();
        for folder in [session.folder.path(), other.path()] {
            run(folder, &["remote", "add", "origin", address]);
        }
        Self { session, server, other }
    }

    /// The other person commits a file and pushes the branch.
    pub fn other_pushes(&self, name: &str, text: &str, branch: &str) {
        let folder = self.other.path();
        let path = folder.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
        run(folder, &["add", "--force", name]);
        run(folder, &["commit", "--quiet", "-m", &format!("Other {name}")]);
        run(folder, &["push", "--quiet", "origin", &format!("HEAD:{branch}")]);
    }

    pub fn on_server(&self, branch: &str) -> String {
        run(self.server.path(), &["rev-parse", branch]).trim().to_owned()
    }
}

#[test]
fn the_branches_for_the_questions_need_no_connection() {
    let mut session = Session::empty();
    let none = Remotes { branch: Some("main".into()), ..Remotes::default() };
    assert_eq!(session.remotes(), none);
    session.commit(&[("a", "1\n")]);
    let mut pair = Pair::with(session);
    let first = pair.session.id("HEAD");
    let name = on_origin("main");
    let new = Target { name: name.clone(), commit: None, distance: None };
    let names = vec!["origin".into()];
    let alone = Remotes { commit: Some(first.clone()), names, push: Some(new), ..none };
    assert_eq!(pair.session.remotes(), alone);
    pair.session.git(&["push", "--quiet", "origin", "main"]);
    let target = Target { name: name.clone(), commit: Some(first.clone()), distance: Some((0, 0)) };
    let known = Remotes { push: Some(target.clone()), branches: vec![name], ..alone };
    assert_eq!(pair.session.remotes(), known);
    pair.session.git(&["branch", "--quiet", "--set-upstream-to=origin/main"]);
    let followed = Remotes { push: None, upstream: Some(target.clone()), ..known };
    assert_eq!(pair.session.remotes(), followed);

    // A branch that starts from another one, with a destination of its own.
    pair.session.git(&["switch", "--quiet", "--create", "topic", "--track", "origin/main"]);
    pair.session.commit_file("a", "2\n");
    let name = on_origin("topic");
    let new = Target { name, commit: None, distance: None };
    assert_eq!(pair.session.remotes().push, Some(new.clone()));
    pair.session.git(&["remote", "add", "a/b", "/nowhere"]);
    pair.session.git(&["config", "remote.pushDefault", "a/b"]);
    let remotes = pair.session.remotes();
    assert_eq!(remotes.names, ["a/b", "origin"]);
    assert_eq!(remotes.upstream, Some(Target { distance: Some((1, 0)), ..target }));
    let name = RemoteBranch { remote: "a/b".into(), branch: "topic".into() };
    assert_eq!(remotes.push, Some(Target { name, ..new }));
    // A branch in the same repository is not on a server.
    pair.session.git(&["branch", "--quiet", "--set-upstream-to=main"]);
    assert_eq!(pair.session.remotes().upstream, None);
    pair.session.git(&["checkout", "--quiet", "--detach"]);
    let remotes = pair.session.remotes();
    assert_eq!((remotes.branch, remotes.upstream, remotes.push), (None, None, None));
}

#[test]
fn a_push_sends_the_commits_that_the_view_shows() {
    let mut pair = Pair::with(Session::new(&[("a", "1\n")]));
    let push = Push { sets_upstream: true, ..pair.session.push_to("new/name") };
    let answer = pair.session.step(GitStep::Push(push.clone()));
    assert!(matches!(answer, Ok(Answer::Pushed { is_same: false, .. })), "{answer:?}");
    assert_eq!(pair.on_server("new/name"), pair.session.id("HEAD"));
    let upstream = pair.session.look(&[]).upstream.unwrap();
    assert_eq!((upstream.name.as_str(), upstream.distance), ("origin/new/name", Some((0, 0))));
    let answer = pair.session.step(GitStep::Push(push.clone()));
    assert!(matches!(answer, Ok(Answer::Pushed { is_same: true, .. })), "{answer:?}");
    // The branch has another commit now, or another branch is the current one.
    pair.session.commit_file("a", "2\n");
    assert_eq!(pair.session.step(GitStep::Push(push.clone())), Err(Problem::Outdated));
    pair.session.git(&["switch", "--quiet", "--create", "topic", &push.commit]);
    assert_eq!(pair.session.step(GitStep::Push(push.clone())), Err(Problem::Outdated));
    for (remote, branch) in [("other", "main"), ("origin", "a b"), ("--all", "main")] {
        let to = RemoteBranch { remote: remote.into(), branch: branch.into() };
        let push = Push { to, ..pair.session.push_to("main") };
        assert!(pair.session.step(GitStep::Push(push)).is_err());
    }
    assert_eq!(run(pair.server.path(), &["branch"]).trim(), "new/name");
}

#[test]
fn a_push_never_replaces_commits_by_itself() {
    let mut pair = Pair::new(&[("a", "1\n")]);
    pair.other_pushes("b", "1\n", "main");
    let theirs = pair.on_server("main");
    pair.session.commit_file("a", "2\n");
    let push = pair.session.push_to("main");
    let expected = "origin/main has commits that are not in main. Pull them first";
    assert_eq!(reason(pair.session.step(GitStep::Push(push.clone()))), expected);
    pair.session.git(&["fetch", "--quiet"]);
    assert_eq!(reason(pair.session.step(GitStep::Push(push.clone()))), expected);
    // The history of a main branch never changes.
    let forced = Push { replaces: Some(theirs.clone()), ..push };
    assert_eq!(pair.session.step(GitStep::Push(forced)), Err(Problem::BadChange));
    assert_eq!(pair.on_server("main"), theirs);
}

#[test]
fn a_push_with_force_replaces_only_what_the_question_named() {
    let mut pair = Pair::new(&[("a", "1\n")]);
    pair.other_pushes("b", "1\n", "topic");
    let seen = pair.on_server("topic");
    pair.session.commit_file("a", "2\n");
    let forced = Push { replaces: Some(seen), ..pair.session.push_to("topic") };
    pair.other_pushes("b", "2\n", "topic");
    let newer = pair.on_server("topic");
    let expected = "origin/topic has changed since the last fetch, so it stays as it is";
    assert_eq!(reason(pair.session.step(GitStep::Push(forced.clone()))), expected);
    assert_eq!(pair.on_server("topic"), newer);
    let forced = Push { replaces: Some(newer), ..forced };
    assert!(matches!(pair.session.step(GitStep::Push(forced)), Ok(Answer::Pushed { .. })));
    assert_eq!(pair.on_server("topic"), pair.session.id("HEAD"));
}

#[test]
fn a_fetch_names_the_branches_with_new_commits() {
    let mut pair = Pair::new(&[("a", "1\n")]);
    pair.other_pushes("b", "1\n", "main");
    pair.other_pushes("b", "2\n", "topic");
    let expected = vec!["origin/main".to_owned(), "origin/topic".to_owned()];
    let remote = Some("origin".to_owned());
    let answer = pair.session.step(GitStep::Fetch { remote: remote.clone() });
    let Ok(Answer::Fetched { changed, commit: None, .. }) = answer else { panic!("{answer:?}") };
    assert_eq!(changed, expected);
    let answer = pair.session.step(GitStep::Fetch { remote });
    let Ok(Answer::Fetched { changed, .. }) = answer else { panic!("{answer:?}") };
    assert_eq!(changed, Vec::<String>::new());
    pair.other_pushes("b", "3\n", "main");
    pair.other_pushes("b", "4\n", "topic");
    let answer = pair.session.step(GitStep::FetchBranch(on_origin("topic")));
    let Ok(Answer::Fetched { changed, commit, .. }) = answer else { panic!("{answer:?}") };
    assert_eq!((changed, commit), (expected[1..].to_vec(), Some(pair.on_server("topic"))));
    let answer = pair.session.step(GitStep::Fetch { remote: None });
    let Ok(Answer::Fetched { changed, .. }) = answer else { panic!("{answer:?}") };
    assert_eq!(changed, expected[..1]);
    let answer = pair.session.step(GitStep::FetchBranch(on_origin("gone")));
    assert_eq!(reason(answer), "There is no origin/gone");
    let answer = pair.session.step(GitStep::Fetch { remote: Some("--upload-pack=x".into()) });
    assert_eq!(reason(answer), "There is no remote --upload-pack=x");
}

#[test]
fn a_pull_moves_the_branch_forward() {
    let mut pair = Pair::new(&[("a", "1\n"), ("mine", "1\n")]);
    assert_eq!(pair.session.pull("main", None), Ok(Combined::Nothing));
    pair.other_pushes("a", "2\n", "main");
    pair.other_pushes("folder/new", "1\n", "main");
    // Changes in other files stay.
    pair.session.write("mine", "2\n");
    pair.session.write("untracked", "1\n");
    assert_eq!(pair.session.pull("main", None), Ok(Combined::Forward { commits: 2 }));
    assert_eq!(pair.session.id("HEAD"), pair.on_server("main"));
    assert_eq!(pair.session.status(), " M mine\n?? untracked");
    pair.session.commit_file("mine", "2\n");
    assert_eq!(pair.session.pull("main", None), Ok(Combined::Nothing));
}

#[test]
fn a_pull_into_an_empty_repository_brings_the_first_commit() {
    let mut pair = Pair::with(Session::empty());
    pair.other_pushes("a", "1\n", "main");
    pair.session.step(GitStep::FetchBranch(on_origin("main"))).unwrap();
    let own = Combination {
        branch: "main".into(),
        commit: None,
        from: "origin/main".into(),
        other: pair.on_server("main"),
        how: None,
    };
    pair.session.write("a", "mine\n");
    let answer = pair.session.step(GitStep::Combine(own.clone()));
    let expected = "The new commits would overwrite the untracked a. Move it away first";
    assert_eq!(reason(answer), expected);
    pair.session.git(&["add", "a"]);
    let answer = pair.session.step(GitStep::Combine(own.clone()));
    assert_eq!(reason(answer), "Take a out of the staged changes first, before the first commit");
    pair.session.git(&["rm", "--quiet", "--force", "a"]);
    let answer = pair.session.step(GitStep::Combine(own));
    assert_eq!(answer, Ok(Answer::Combined(Combined::Forward { commits: 1 })));
    assert_eq!((pair.session.read("a").as_str(), pair.session.status().as_str()), ("1\n", ""));
}

#[test]
fn a_pull_asks_or_follows_the_setting_if_both_sides_have_commits() {
    let mut pair = Pair::new(&[("a", "1\n"), ("b", "1\n")]);
    pair.other_pushes("a", "2\n", "main");
    pair.session.commit_file("b", "2\n");
    let start = pair.session.id("HEAD");
    let undecided = Combined::Undecided { own: 1, commits: 1 };
    assert_eq!(pair.session.pull("main", None), Ok(undecided));
    assert_eq!(pair.session.id("HEAD"), start);
    let merged = pair.session.pull("main", Some(Combine::Merge));
    assert_eq!(merged, Ok(Combined::Merged { commits: 1 }));
    let title = pair.session.git(&["log", "-1", "--format=%s"]);
    assert_eq!(title.trim(), "Merge remote-tracking branch 'origin/main'");
    assert_eq!(pair.session.id("HEAD^2"), pair.on_server("main"));
    let rebased = Ok(Combined::Rebased { own: 1, left_out: 0, commits: 1 });
    for (settings, expected) in [
        (vec![("pull.rebase", "true")], rebased.clone()),
        (vec![("pull.rebase", "merges")], rebased.clone()),
        (vec![("pull.rebase", "false")], Ok(Combined::Merged { commits: 1 })),
        (vec![("pull.rebase", "false"), ("branch.main.rebase", "true")], rebased),
    ] {
        pair.session.git(&["reset", "--hard", "--quiet", &start]);
        for (name, value) in settings {
            pair.session.git(&["config", name, value]);
        }
        assert_eq!(pair.session.pull("main", None), expected);
    }
    assert_eq!(pair.session.id("HEAD^"), pair.on_server("main"));
    assert_eq!((pair.session.read("a").as_str(), pair.session.read("b").as_str()), ("2\n", "2\n"));
}

#[test]
fn a_rebase_tells_which_commits_it_has_left_out() {
    let mut pair = Pair::new(&[("a", "1\n"), ("b", "1\n")]);
    pair.other_pushes("a", "2\n", "main");
    // The same change with another message, and then a change of its own.
    pair.session.commit_file("a", "2\n");
    let start = pair.session.id("HEAD");
    let rebased = pair.session.pull("main", Some(Combine::Rebase));
    assert_eq!(rebased, Ok(Combined::Rebased { own: 0, left_out: 1, commits: 1 }));
    assert_eq!(pair.session.id("HEAD"), pair.on_server("main"));
    pair.session.git(&["reset", "--hard", "--quiet", &start]);
    pair.session.commit_file("b", "2\n");
    let rebased = pair.session.pull("main", Some(Combine::Rebase));
    assert_eq!(rebased, Ok(Combined::Rebased { own: 1, left_out: 1, commits: 1 }));
    assert_eq!(pair.session.id("HEAD^"), pair.on_server("main"));
}

/// Git for Windows has such a file with the same setting.
#[test]
fn a_pull_asks_in_spite_of_a_setting_for_the_whole_computer() {
    let folder = tempfile::tempdir().unwrap();
    let system = folder.path().join("system");
    fs::write(&system, "[pull]\n\trebase = false\n").unwrap();
    let mut host = Command::new(shared::HOST);
    host.env("GIT_CONFIG_SYSTEM", system).env_remove("GIT_CONFIG_NOSYSTEM");
    let mut session = Session::with(host);
    session.ask(shared::trust(session.folder.path())).unwrap();
    session.commit(&[("a", "1\n")]);
    let mut pair = Pair::with(session);
    pair.session.git(&["push", "--quiet", "--set-upstream", "origin", "main"]);
    run(pair.other.path(), &["pull", "--quiet", "origin", "main"]);
    pair.other_pushes("b", "1\n", "main");
    pair.session.commit_file("c", "1\n");
    let undecided = Combined::Undecided { own: 1, commits: 1 };
    assert_eq!(pair.session.pull("main", None), Ok(undecided));
}

/// The state of a repository, which a refused pull must not change.
fn state(session: &Session, names: &[&str]) -> (String, String, Vec<String>) {
    let texts = names.iter().map(|name| session.read(name)).collect();
    (session.id("HEAD"), session.status(), texts)
}

#[test]
fn a_pull_refuses_if_local_changes_are_in_the_way() {
    let files = [("a", "1\n"), ("b", "1\n"), (".gitignore", "ignored\ncache\n")];
    let mut pair = Pair::new(&files);
    pair.other_pushes("a", "2\n", "main");
    pair.other_pushes("new", "theirs\n", "main");
    pair.other_pushes("ignored", "theirs\n", "main");
    pair.other_pushes("deep/er/file", "theirs\n", "main");
    pair.other_pushes("cache", "theirs\n", "main");
    let own =
        "Commit or discard your changes in a first, because the new commits change the same files";
    let untracked = |name: &str| {
        format!("The new commits would overwrite the untracked {name}. Move it away first")
    };
    // The same rules hold with and without own commits.
    for has_commit in [false, true] {
        if has_commit {
            pair.session.commit_file("b", "2\n");
        }
        for (name, text, reason) in [
            ("a", "mine\n", own.to_owned()),
            ("new", "mine\n", untracked("new")),
            // Git itself would overwrite an ignored file.
            ("ignored", "mine\n", untracked("ignored")),
            ("deep", "mine\n", untracked("deep")),
            ("cache/one", "mine\n", untracked("cache/one")),
        ] {
            pair.session.write(name, text);
            let before = state(&pair.session, &[name, "b"]);
            for how in [None, Some(Combine::Merge), Some(Combine::Rebase)] {
                let problem = pair.session.pull("main", how).unwrap_err();
                assert_eq!(problem, Problem::System(reason.clone()), "{name}");
                assert_eq!(state(&pair.session, &[name, "b"]), before, "{name}");
            }
            match name {
                "a" => _ = pair.session.git(&["checkout", "--quiet", "a"]),
                "cache/one" => fs::remove_dir_all(pair.session.path("cache")).unwrap(),
                _ => fs::remove_file(pair.session.path(name)).unwrap(),
            }
        }
    }
    // A merge makes a commit of the staged changes, and a rebase needs a clean state.
    pair.session.write("b", "3\n");
    let problem = pair.session.pull("main", Some(Combine::Rebase)).unwrap_err();
    let expected = "Commit or discard the changes in b first, before a rebase";
    assert_eq!(problem, Problem::System(expected.into()));
    pair.session.git(&["add", "b"]);
    let problem = pair.session.pull("main", Some(Combine::Merge)).unwrap_err();
    let expected = "Commit b first, because a merge would commit the staged changes too";
    assert_eq!(problem, Problem::System(expected.into()));
    pair.session.git(&["reset", "--quiet"]);
    let merged = pair.session.pull("main", Some(Combine::Merge));
    assert_eq!(merged, Ok(Combined::Merged { commits: 5 }));
    assert_eq!((pair.session.status().as_str(), pair.session.read("b").as_str()), (" M b", "3\n"));
}

/// Git overwrites or deletes an ignored file without a message.
#[test]
fn a_pull_keeps_a_file_that_an_own_commit_has_taken_out_of_git() {
    let mut pair = Pair::new(&[("a", "1\n"), ("settings", "default\n")]);
    pair.other_pushes("a", "2\n", "main");
    pair.session.git(&["rm", "--quiet", "--cached", "settings"]);
    pair.session.commit_file(".gitignore", "settings\nlog\n");
    // Another own commit has a file only for a while.
    pair.session.commit_file("log", "old\n");
    pair.session.git(&["rm", "--quiet", "--cached", "log"]);
    pair.session.git(&["commit", "--quiet", "-m", "Without the log"]);
    pair.session.write("settings", "mine\n");
    fs::remove_file(pair.session.path("log")).unwrap();
    let refused = |name: &str| {
        let text = format!("The rebase would overwrite the untracked {name}. Move it away first");
        Err(Problem::System(text))
    };
    let before = state(&pair.session, &["settings", "a"]);
    assert_eq!(pair.session.pull("main", Some(Combine::Rebase)), refused("settings"));
    assert_eq!(state(&pair.session, &["settings", "a"]), before);
    fs::rename(pair.session.path("settings"), pair.session.path("log")).unwrap();
    assert_eq!(pair.session.pull("main", Some(Combine::Rebase)), refused("log"));
    assert_eq!(pair.session.read("log"), "mine\n");
    // A merge does not write these files.
    fs::rename(pair.session.path("log"), pair.session.path("settings")).unwrap();
    let start = pair.session.id("HEAD");
    let merged = pair.session.pull("main", Some(Combine::Merge));
    assert_eq!(merged, Ok(Combined::Merged { commits: 1 }));
    assert_eq!(pair.session.read("settings"), "mine\n");
    pair.session.git(&["reset", "--hard", "--quiet", &start]);
    fs::remove_file(pair.session.path("settings")).unwrap();
    let rebased = pair.session.pull("main", Some(Combine::Rebase));
    assert_eq!(rebased, Ok(Combined::Rebased { own: 3, left_out: 0, commits: 1 }));
}

/// Git puts a new file of the other side into the folder with the new name.
#[test]
fn a_pull_keeps_an_ignored_file_in_a_renamed_folder() {
    let mut pair = Pair::new(&[("old/1", "1\n2\n3\n"), ("old/2", "a\nb\nc\n"), ("a", "1\n")]);
    pair.other_pushes("old/new", "theirs\n", "main");
    pair.session.git(&["mv", "old", "own"]);
    pair.session.commit_file(".gitignore", "own/new\n");
    pair.session.write("own/new", "mine\n");
    let before = state(&pair.session, &["own/new"]);
    for (how, what) in [(Combine::Merge, "merge"), (Combine::Rebase, "rebase")] {
        let reason =
            format!("The {what} would overwrite the untracked own/new. Move it away first");
        assert_eq!(pair.session.pull("main", Some(how)), Err(Problem::System(reason)));
        assert_eq!(state(&pair.session, &["own/new"]), before);
    }
    fs::remove_file(pair.session.path("own/new")).unwrap();
    pair.session.git(&["config", "merge.directoryRenames", "true"]);
    let merged = pair.session.pull("main", Some(Combine::Merge));
    assert_eq!(merged, Ok(Combined::Merged { commits: 1 }));
    assert_eq!(pair.session.read("own/new"), "theirs\n");
}

/// On Windows and macOS, `Readme` and `README` are the same file. Elsewhere, a hard link stands for that.
#[test]
fn a_pull_finds_a_file_whose_name_has_another_case() {
    let mut pair = Pair::new(&[("Readme", "1\n"), ("a", "1\n")]);
    pair.session.git(&["config", "core.ignorecase", "true"]);
    let _ = fs::hard_link(pair.session.path("Readme"), pair.session.path("README"));
    run(pair.other.path(), &["mv", "Readme", "README"]);
    pair.other_pushes("README", "2\n", "main");
    assert_eq!(pair.session.pull("main", None), Ok(Combined::Forward { commits: 1 }));
    assert_eq!(pair.session.git(&["ls-files"]), "README\na\n");
    assert_eq!(pair.session.read("README"), "2\n");

    pair.session.write("Notes", "mine\n");
    pair.session.git(&["add", "Notes"]);
    pair.other_pushes("NOTES", "theirs\n", "main");
    let problem = pair.session.pull("main", None).unwrap_err();
    let Problem::System(reason) = &problem else { panic!("{problem:?}") };
    assert!(reason.starts_with("Commit or discard your changes in Notes first"), "{reason}");
    assert_eq!(pair.session.read("Notes"), "mine\n");
}

#[test]
fn a_merge_and_a_rebase_say_what_a_hook_has_stopped() {
    let mut pair = Pair::new(&[("a", "1\n")]);
    pair.other_pushes("b", "1\n", "main");
    pair.session.commit_file("c", "1\n");
    let hook = |name: &str, text: &str| {
        let hook = pair.session.path(&format!(".git/hooks/{name}"));
        write_program(&hook, &format!("#!/bin/sh\n{text}exit 1\n"));
    };
    hook("pre-rebase", "echo 'Use a merge'\n");
    hook("pre-merge-commit", "echo 'The tests fail:'\necho one\n");
    let before = state(&pair.session, &["a", "c"]);
    let problem = pair.session.pull("main", Some(Combine::Rebase)).unwrap_err();
    let Problem::GitFailed { reason, output, is_clear: false } = problem else {
        panic!("{problem:?}")
    };
    assert_eq!(reason, "Not rebased: The pre-rebase hook refused to rebase.");
    assert!(output.contains("Use a merge"), "{output}");
    assert_eq!(state(&pair.session, &["a", "c"]), before);
    let problem = pair.session.pull("main", Some(Combine::Merge)).unwrap_err();
    let Problem::GitFailed { reason, output, is_clear: false } = problem else {
        panic!("{problem:?}")
    };
    assert_eq!(reason, "Not merged yet. A hook or Git stopped it: The tests fail");
    assert!(output.starts_with("The tests fail:\none\n"), "{output}");
    // The next commit can still finish the merge.
    assert_eq!(pair.session.merges().as_deref(), Some("origin/main"));
}

#[test]
fn a_pull_waits_for_the_end_of_a_merge() {
    let mut pair = Pair::new(&[("a", "1\n")]);
    pair.other_pushes("a", "theirs\n", "main");
    pair.session.commit_file("a", "mine\n");
    let merged = pair.session.pull("main", Some(Combine::Merge));
    let paths = vec!["a".into()];
    assert_eq!(merged, Ok(Combined::Conflicts { how: Combine::Merge, paths }));
    assert_eq!(pair.session.merges().as_deref(), Some("origin/main"));
    let problem = pair.session.pull("main", None).unwrap_err();
    assert_eq!(problem, Problem::System("Finish the merge first".into()));
}

#[test]
fn a_pull_refuses_another_state_than_the_shown_one() {
    let mut pair = Pair::new(&[("a", "1\n")]);
    pair.other_pushes("a", "2\n", "main");
    pair.session.git(&["fetch", "--quiet"]);
    let own = Combination {
        branch: "main".into(),
        commit: Some(pair.session.id("HEAD")),
        from: "origin/main".into(),
        other: pair.on_server("main"),
        how: None,
    };
    let step = |own: &Combination| GitStep::Combine(own.clone());
    for other in ["--abort", "HEAD", "0123456789", ""] {
        let own = Combination { other: other.into(), ..own.clone() };
        assert_eq!(pair.session.step(step(&own)), Err(Problem::BadChange), "{other}");
    }
    pair.session.commit_file("b", "1\n");
    assert_eq!(pair.session.step(step(&own)), Err(Problem::Outdated));
    pair.session.git(&["switch", "--quiet", "--create", "topic", own.commit.as_ref().unwrap()]);
    assert_eq!(pair.session.step(step(&own)), Err(Problem::Outdated));
    // Two histories without a common start.
    pair.session.git(&["switch", "--quiet", "--orphan", "alone"]);
    pair.session.commit(&[("c", "1\n")]);
    let commit = Some(pair.session.id("HEAD"));
    let own = Combination { branch: "alone".into(), commit, ..own };
    let expected = "alone and origin/main do not have a common commit";
    assert_eq!(reason(pair.session.step(step(&own))), expected);
}

#[test]
fn steps_with_a_server_need_trust() {
    let session = Session::without_trust();
    session.commit(&[("a", "1\n")]);
    let mut pair = Pair::with(session);
    write_program(&pair.session.path(".git/hooks/pre-push"), "#!/bin/sh\ntouch ran\n");
    let own = Combination {
        branch: "main".into(),
        commit: Some(pair.session.id("HEAD")),
        from: "origin/main".into(),
        other: pair.session.id("HEAD"),
        how: None,
    };
    for step in [
        GitStep::Push(pair.session.push_to("main")),
        GitStep::Fetch { remote: None },
        GitStep::FetchBranch(on_origin("main")),
        GitStep::Combine(own),
    ] {
        let answer = pair.session.step(step);
        assert!(matches!(answer, Err(Problem::NotTrusted { .. })), "{answer:?}");
    }
    assert!(!pair.session.path("ran").exists());
    // The look before the question needs none.
    assert_eq!(pair.session.remotes().names, ["origin"]);
}

#[test]
fn a_hook_and_the_server_explain_why_they_refuse_a_push() {
    let mut pair = Pair::new(&[("a", "1\n")]);
    pair.session.commit_file("a", "2\n");
    let hook = pair.server.path().join("hooks/pre-receive");
    write_program(&hook, "#!/bin/sh\necho 'Use a branch'\nexit 1\n");
    let push = GitStep::Push(pair.session.push_to("main"));
    let answer = pair.session.step(push.clone());
    let Err(Problem::GitFailed { reason, output, is_clear: false }) = answer else {
        panic!("{answer:?}")
    };
    assert_eq!(reason, "The server refuses the push: pre-receive hook declined");
    assert!(output.contains("remote: Use a branch"), "{output}");
    let hook = pair.session.path(".git/hooks/pre-push");
    write_program(&hook, "#!/bin/sh\necho 'The tests fail' >&2\nexit 1\n");
    let answer = pair.session.step(push.clone());
    let Err(Problem::GitFailed { reason, is_clear: false, .. }) = answer else {
        panic!("{answer:?}")
    };
    assert_eq!(reason, "Not pushed. A hook or Git stopped it: The tests fail");
    // Most programs write their reports to the standard output, where the results of Git are too.
    write_program(&hook, "#!/bin/sh\necho 'To do:'\necho '!\t1\t2'\nexit 1\n");
    let answer = pair.session.step(push.clone());
    let Err(Problem::GitFailed { reason, output, is_clear: false }) = answer else {
        panic!("{answer:?}")
    };
    assert_eq!(reason, "Not pushed. A hook or Git stopped it: To do");
    assert!(output.contains("\n!\t1\t2\n"), "{output}");
    write_program(&hook, "#!/bin/sh\necho 'All tests pass'\n");
    fs::remove_file(pair.server.path().join("hooks/pre-receive")).unwrap();
    let answer = pair.session.step(push);
    let Ok(Answer::Pushed { is_same: false, output }) = answer else { panic!("{answer:?}") };
    assert!(output.starts_with("All tests pass\n"), "{output}");
}

/// A server that wants a password would wait for it forever.
#[test]
fn a_missing_password_is_an_error_and_not_a_question() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let _ = stream.read(&mut [0; 4096]);
            let head = "HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"a\"\r\n";
            let _ = write!(stream, "{head}Content-Length: 0\r\nConnection: close\r\n\r\n");
        }
    });
    let mut host = Command::new(shared::HOST);
    host.env("no_proxy", "*").env("GIT_CONFIG_GLOBAL", "").env("GIT_CONFIG_SYSTEM", "");
    host.env_remove("GIT_ASKPASS").env_remove("SSH_ASKPASS");
    let mut session = Session::with(host);
    session.ask(shared::trust(session.folder.path())).unwrap();
    session.commit(&[("a", "1\n")]);
    session.git(&["remote", "add", "origin", &format!("{address}/a.git")]);
    // Git for Windows has a program that asks for passwords in a window. An empty name removes it.
    session.git(&["config", "credential.helper", ""]);
    let expected = format!("Git is missing the password for {address}. Sign in once in a terminal");
    for step in
        [GitStep::Fetch { remote: Some("origin".into()) }, GitStep::Push(session.push_to("main"))]
    {
        assert_eq!(reason(session.step(step)), expected);
    }
}

/// With a terminal, SSH would ask there and wait.
#[cfg(target_os = "linux")]
#[test]
fn a_step_with_a_server_has_no_terminal() {
    let mut session = Session::new(&[("a", "1\n")]);
    write_program(&session.path("ssh.sh"), "#!/bin/sh\ncat /proc/$$/stat > stat\nexit 1\n");
    session.git(&["remote", "add", "origin", "ssh://example.invalid/a.git"]);
    let program = session.path("ssh.sh");
    session.git(&["config", "core.sshCommand", program.to_str().unwrap()]);
    session.step(GitStep::Fetch { remote: Some("origin".into()) }).unwrap_err();
    // After the name of the program: its state, parent, group, session and terminal.
    let fields = |text: String| {
        let rest = text.rsplit_once(") ").unwrap().1.to_owned();
        rest.split(' ').skip(3).take(2).map(str::to_owned).collect::<Vec<_>>()
    };
    let own = fields(session.read("stat"));
    assert_eq!(own[1], "0");
    assert_ne!(own[0], fields(fs::read_to_string("/proc/self/stat").unwrap())[0]);
}

/// Starts a fetch with a program in place of SSH that never answers. Returns the ID of the call.
#[cfg(unix)]
fn start_endless_fetch(session: &mut Session) -> u64 {
    let ssh = "#!/bin/sh\n(sleep 60; touch late) &\ntouch started\nsleep 60\ntouch late\n";
    write_program(&session.path("ssh.sh"), ssh);
    session.git(&["remote", "add", "origin", "ssh://example.invalid/a.git"]);
    let program = session.path("ssh.sh");
    session.git(&["config", "core.sshCommand", program.to_str().unwrap()]);
    let start = Instant::now();
    let id = session.next;
    session.next += 1;
    let step = GitStep::Fetch { remote: Some("origin".into()) };
    session.connection.send(Request { id, call: Call::Git { folder: session.folder(), step } });
    while !session.path("started").exists() {
        assert!(start.elapsed() < Duration::from_secs(20));
        thread::sleep(Duration::from_millis(10));
    }
    id
}

#[cfg(unix)]
#[test]
fn a_fetch_ends_with_the_host() {
    let mut session = Session::new(&[("a", "1\n")]);
    start_endless_fetch(&mut session);
    let Session { connection, news, folder: _folder, .. } = session;
    drop(connection);
    let start = Instant::now();
    while !matches!(news.recv_timeout(Duration::from_secs(20)).unwrap(), News::Closed(_)) {}
    assert!(start.elapsed() < Duration::from_secs(20));
}

#[cfg(unix)]
#[test]
fn a_step_with_a_server_can_stop_and_the_view_works_until_then() {
    let mut session = Session::new(&[("a", "1\n")]);
    let start = Instant::now();
    let id = start_endless_fetch(&mut session);
    assert_eq!(session.look(&[]).branch.as_deref(), Some("main"));
    session.connection.send(Request { id: session.next, call: Call::StopGit { call: id } });
    session.next += 1;
    assert_eq!(session.wait_for(id), Err(Problem::Stopped));
    assert!(start.elapsed() < Duration::from_secs(20));
    // A second stop has nothing to do, and the next step runs.
    session.connection.send(Request { id: session.next, call: Call::StopGit { call: id } });
    session.next += 1;
    session.git(&["remote", "set-url", "origin", session.folder.path().to_str().unwrap()]);
    let answer = session.step(GitStep::Fetch { remote: Some("origin".into()) });
    assert!(matches!(answer, Ok(Answer::Fetched { .. })), "{answer:?}");
    assert!(!session.path("late").exists());
}
