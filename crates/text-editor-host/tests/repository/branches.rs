//! The list of the branches, and the steps that switch, create, rename and delete them.

use std::fs;
use std::process::Command;

use text_editor_protocol::{
    Answer, Branch, Branched, Branches, DeletedBranch, GitStep, Problem, RemoteBranch, Start,
    Switch,
};

use super::{Session, run, write_program};

fn on(branch: &str) -> Start {
    Start::Branch(branch.into())
}

fn on_server(name: &str, follows: bool) -> Start {
    Start::Remote { name: name.into(), follows }
}

fn reason(result: Result<Branched, Problem>) -> String {
    match result {
        Err(Problem::System(reason) | Problem::GitFailed { reason, .. }) => reason,
        other => panic!("{other:?}"),
    }
}

impl Session {
    fn branch(&mut self, step: GitStep) -> Result<Branched, Problem> {
        match self.step(step)? {
            Answer::Branched(done) => Ok(done),
            other => panic!("{other:?}"),
        }
    }

    fn switch(&mut self, to: &str, start: Option<Start>) -> Result<Branched, Problem> {
        self.branch(GitStep::Switch(Switch { to: to.into(), start, stashes: false }))
    }

    fn create(&mut self, name: &str, start: Start) -> Result<Branched, Problem> {
        self.branch(GitStep::CreateBranch { name: name.into(), start })
    }

    fn delete(&mut self, name: &str, is_sure: bool) -> Result<Branched, Problem> {
        let commit = self.id(name);
        self.branch(GitStep::DeleteBranch { name: name.into(), commit, is_sure })
    }

    fn rename(&mut self, from: &str, to: &str) -> Result<Branched, Problem> {
        self.branch(GitStep::RenameBranch { from: from.into(), to: to.into() })
    }

    fn branches(&mut self) -> Branches {
        let answer = self.step(GitStep::Branches);
        let Ok(Answer::Branches(branches)) = answer else { panic!("{answer:?}") };
        *branches
    }

    fn current(&self) -> String {
        self.git(&["branch", "--show-current"]).trim().to_owned()
    }

    /// Commits all files on a day of 2026.
    fn commit_on_day(&self, day: u32, title: &str) {
        self.git(&["add", "--all"]);
        let output = Command::new("git")
            .arg("-C")
            .arg(self.folder.path())
            .args(["commit", "--quiet", "--allow-empty", "-m", title])
            .env("GIT_COMMITTER_DATE", format!("2026-01-{day:02}T12:00:00Z"))
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
    }
}

#[test]
fn the_list_begins_with_the_last_branch_and_the_newest_commits() {
    let mut session = Session::empty();
    assert_eq!(
        session.branches(),
        Branches { current: Some("main".into()), ..Branches::default() }
    );
    session.write("a", "1\n");
    session.commit_on_day(1, "Start");
    for (day, name) in [(3, "new"), (2, "old"), (4, "last/one")] {
        session.git(&["switch", "--quiet", "--create", name, "main"]);
        session.commit_on_day(day, &format!("Work on {name}"));
    }
    let server = tempfile::tempdir().unwrap();
    run(server.path(), &["init", "--quiet", "--bare", "-b", "main"]);
    session.git(&["remote", "add", "origin", server.path().to_str().unwrap()]);
    session.git(&["push", "--quiet", "--set-upstream", "origin", "new", "main"]);
    session.git(&["remote", "set-head", "origin", "main"]);
    session.git(&["switch", "--quiet", "old"]);
    session.git(&["switch", "--quiet", "main"]);
    let branch = |name: &str, title: &str, upstream: Option<&str>| Branch {
        name: name.into(),
        server: name
            .strip_prefix("origin/")
            .map(|branch| RemoteBranch { remote: "origin".into(), branch: branch.into() }),
        commit: session.id(name),
        title: title.into(),
        upstream: upstream.map(str::to_owned),
    };
    let list = vec![
        branch("old", "Work on old", None),
        branch("last/one", "Work on last/one", None),
        branch("new", "Work on new", Some("origin/new")),
        branch("main", "Start", Some("origin/main")),
        branch("origin/new", "Work on new", None),
        branch("origin/main", "Start", None),
    ];
    let commit = Some(session.id("main"));
    assert_eq!(session.branches(), Branches { current: Some("main".into()), commit, list });
    session.git(&["switch", "--quiet", "--detach"]);
    assert_eq!(session.branches().current, None);
}

/// A repository with the branches `main` and `topic`, which differ in `a` and `new`.
fn with_topic() -> Session {
    let session = Session::new(&[("a", "1\n2\n3\n"), ("b", "1\n"), ("c", "1\n")]);
    session.git(&["switch", "--quiet", "--create", "topic"]);
    session.commit(&[("a", "1\n2\nthree\n"), ("new", "of topic\n")]);
    session.git(&["switch", "--quiet", "main"]);
    session
}

#[test]
fn a_switch_takes_the_changes_along() {
    let mut session = with_topic();
    session.write("b", "2\n");
    session.write("c", "staged\n");
    session.git(&["add", "c"]);
    session.write("c", "2\n");
    session.write("untracked", "1\n");
    let before = session.status();
    let done = session.switch("topic", None);
    assert_eq!(done, Ok(Branched::Switched { is_stashed: false }));
    assert_eq!((session.current().as_str(), session.status()), ("topic", before.clone()));
    assert_eq!(
        (session.read("a").as_str(), session.staged("c").as_str()),
        ("1\n2\nthree\n", "staged\n")
    );
    // Git can carry the change, because both branches have the same `b`.
    assert_eq!(session.read("b"), "2\n");
    // A new branch at the current commit changes no file, so all changes fit.
    session.write("a", "mine\n");
    let before = session.status();
    let done = session.switch("next", Some(on("topic")));
    assert_eq!(done, Ok(Branched::Switched { is_stashed: false }));
    assert_eq!((session.current().as_str(), session.status()), ("next", before));
}

#[test]
fn the_stash_takes_changes_that_do_not_fit() {
    let mut session = with_topic();
    session.write("a", "one\n2\n3\n");
    session.git(&["add", "a"]);
    session.write("b", "2\n");
    session.write("untracked", "1\n");
    let before = session.status();
    let in_way = Ok(Branched::InWay { paths: vec!["a".into()] });
    assert_eq!(session.switch("topic", None), in_way);
    assert_eq!((session.current().as_str(), session.status()), ("main", before.clone()));
    let switch = Switch { to: "topic".into(), start: None, stashes: true };
    let done = session.branch(GitStep::Switch(switch));
    assert_eq!(done, Ok(Branched::Switched { is_stashed: true }));
    assert_eq!((session.current().as_str(), session.status().as_str()), ("topic", "?? untracked"));
    let list = session.git(&["stash", "list", "--format=%gs"]);
    assert_eq!(list, "On main: Changes before the switch to topic\n");
    session.git(&["switch", "--quiet", "main"]);
    session.git(&["stash", "pop", "--quiet", "--index"]);
    assert_eq!(session.status(), before);

    // The other branch can already have the staged change.
    session.git(&["reset", "--quiet", "--hard"]);
    session.write("a", "1\n2\nthree\n");
    session.git(&["add", "a"]);
    let done = session.switch("topic", None);
    assert_eq!(done, Ok(Branched::Switched { is_stashed: false }));
    assert_eq!(session.status(), "?? untracked");
}

#[test]
fn a_switch_never_overwrites_a_file_outside_of_git() {
    let mut session = with_topic();
    session.write(".git/info/exclude", "new\n");
    session.write("new", "mine\n");
    for stashes in [false, true] {
        session.write("b", "2\n");
        let switch = Switch { to: "topic".into(), start: None, stashes };
        let expected = "topic would overwrite the untracked new. Move it away first";
        assert_eq!(reason(session.branch(GitStep::Switch(switch))), expected);
        assert_eq!((session.current().as_str(), session.read("new").as_str()), ("main", "mine\n"));
        assert_eq!(session.status(), " M b");
    }
}

#[test]
fn a_new_branch_starts_at_another_one() {
    let mut session = with_topic();
    let server = tempfile::tempdir().unwrap();
    run(server.path(), &["init", "--quiet", "--bare", "-b", "main"]);
    session.git(&["remote", "add", "origin", server.path().to_str().unwrap()]);
    session.git(&["push", "--quiet", "origin", "topic", "topic:other"]);
    session.git(&["config", "branch.autoSetupMerge", "false"]);
    assert_eq!(session.create("from topic", on("topic")).map_err(drop), Err(()));
    assert_eq!(session.create("fix", on("topic")), Ok(Branched::Done));
    assert_eq!((session.id("fix"), session.current().as_str()), (session.id("topic"), "main"));
    let done = session.switch("other", Some(on_server("origin/other", true)));
    assert_eq!(done, Ok(Branched::Switched { is_stashed: false }));
    let upstream = ["rev-parse", "--abbrev-ref", "other@{upstream}"];
    assert_eq!(
        (session.current().as_str(), session.git(&upstream).trim()),
        ("other", "origin/other")
    );
    assert_eq!(session.create("free", on_server("origin/other", false)), Ok(Branched::Done));
    assert_eq!(session.git(&["for-each-ref", "--format=%(upstream)", "refs/heads/free"]), "\n");
    let main = session.id("main");
    assert_eq!(session.create("first", Start::Commit(main.clone())), Ok(Branched::Done));
    assert_eq!(session.id("first"), main);

    for (name, expected) in [
        ("with space", "\"with space\" is not a valid name for a branch"),
        ("-x", "\"-x\" is not a valid name for a branch"),
        ("HEAD", "\"HEAD\" is not a valid name for a branch"),
        ("a..b", "\"a..b\" is not a valid name for a branch"),
        ("topic", "There is a branch topic already"),
        ("topic/one", "Git cannot have topic/one beside the branch topic"),
    ] {
        assert_eq!(reason(session.create(name, on("main"))), expected);
        assert_eq!(reason(session.switch(name, Some(on("main")))), expected);
        assert_eq!(reason(session.rename("fix", name)), expected);
    }
    session.create("part/one", on("main")).unwrap();
    let expected = "Git cannot have part beside the branch part/one";
    assert_eq!(reason(session.create("part", on("main"))), expected);
    for start in [on("gone"), on("--orphan"), on_server("origin/gone", true)] {
        let problem = session.create("late", start).unwrap_err();
        assert_eq!(problem, Problem::Outdated);
    }
    assert_eq!(session.create("late", Start::Commit("HEAD".into())), Err(Problem::BadChange));
    assert_eq!(session.switch("gone", None), Err(Problem::Outdated));
}

#[test]
fn a_renamed_branch_keeps_its_upstream() {
    let mut session = with_topic();
    session.git(&["branch", "--quiet", "--set-upstream-to", "main", "topic"]);
    assert_eq!(session.rename("topic", "better"), Ok(Branched::Done));
    assert_eq!(session.git(&["config", "branch.better.merge"]), "refs/heads/main\n");
    assert_eq!(session.rename("main", "trunk"), Ok(Branched::Done));
    assert_eq!(session.current(), "trunk");
    // The old name is a part of the new one.
    assert_eq!(session.rename("better", "better/still"), Ok(Branched::Done));
    assert_eq!(session.rename("gone", "late"), Err(Problem::Outdated));
}

#[test]
fn a_deleted_branch_comes_back_with_its_settings() {
    let mut session = with_topic();
    session.create("copy", on("topic")).unwrap();
    session.git(&["branch", "--quiet", "--set-upstream-to", "main", "topic"]);
    session.git(&["config", "branch.topic.description", "two\nlines = here"]);
    // The settings of this branch begin with the same letters.
    session.git(&["config", "branch.topic.two.remote", "other"]);
    let commit = session.id("topic");
    let done = session.delete("topic", false);
    let Ok(Branched::Deleted(deleted)) = done else { panic!("{done:?}") };
    let settings = [
        ("branch.topic.remote", "."),
        ("branch.topic.merge", "refs/heads/main"),
        ("branch.topic.description", "two\nlines = here"),
    ];
    let settings = settings.map(|(name, value)| (name.into(), value.into())).to_vec();
    assert_eq!(deleted, DeletedBranch { name: "topic".into(), commit: commit.clone(), settings });
    assert_eq!(session.git(&["branch", "--list", "topic"]), "");
    assert_eq!(session.branch(GitStep::RestoreBranch(deleted.clone())), Ok(Branched::Done));
    assert_eq!(session.id("topic"), commit);
    assert_eq!(session.git(&["config", "branch.topic.description"]), "two\nlines = here\n");
    assert_eq!(session.git(&["config", "branch.topic.merge"]), "refs/heads/main\n");
    let again = session.branch(GitStep::RestoreBranch(deleted.clone()));
    assert_eq!(reason(again), "There is a branch topic already");
    // Another setting would be a way to run a program.
    let settings = vec![("core.fsmonitor".into(), "program".into())];
    let other = DeletedBranch { name: "x".into(), settings, ..deleted };
    assert_eq!(session.branch(GitStep::RestoreBranch(other)), Err(Problem::BadChange));
}

#[test]
fn a_branch_with_commits_of_its_own_is_deleted_only_on_purpose() {
    let mut session = with_topic();
    session.git(&["switch", "--quiet", "topic"]);
    session.commit_file("b", "2\n");
    session.git(&["tag", "marked"]);
    session.git(&["switch", "--quiet", "main"]);
    assert_eq!(session.delete("topic", false), Ok(Branched::OnlyHere { commits: 2 }));
    session.git(&["branch", "part", "topic~1"]);
    assert_eq!(session.delete("topic", false), Ok(Branched::OnlyHere { commits: 1 }));
    session.id("topic");
    let done = session.delete("topic", true);
    assert!(matches!(done, Ok(Branched::Deleted(_))), "{done:?}");
    // The branch on a server counts too.
    let server = tempfile::tempdir().unwrap();
    run(server.path(), &["init", "--quiet", "--bare", "-b", "main"]);
    session.git(&["remote", "add", "origin", server.path().to_str().unwrap()]);
    session.git(&["push", "--quiet", "origin", "part"]);
    let step = |commit: &str| {
        let (name, commit) = ("part".into(), commit.into());
        GitStep::DeleteBranch { name, commit, is_sure: false }
    };
    assert_eq!(session.branch(step(&session.id("main"))), Err(Problem::Outdated));
    let done = session.branch(step(&session.id("part")));
    assert!(matches!(done, Ok(Branched::Deleted(_))), "{done:?}");

    let expected = "main is the current branch. Switch to another one first";
    assert_eq!(reason(session.delete("main", true)), expected);
}

#[test]
fn a_branch_in_another_folder_stays_there() {
    let mut session = with_topic();
    let other = tempfile::tempdir().unwrap();
    let folder = other.path().join("tree");
    session.git(&["worktree", "add", "--quiet", folder.to_str().unwrap(), "topic"]);
    for result in [session.switch("topic", None), session.delete("topic", true)] {
        let Err(Problem::GitFailed { reason, output, is_clear: false }) = result else {
            panic!("{result:?}")
        };
        assert_eq!(reason, "topic is the current branch of another folder");
        assert!(output.lines().last().unwrap().ends_with("tree"), "{output}");
    }
}

#[test]
fn a_switch_waits_for_the_end_of_a_merge() {
    let mut session = with_topic();
    session.commit_file("a", "1\n2\ndrei\n");
    let merge =
        Command::new("git").arg("-C").arg(session.folder.path()).args(["merge", "topic"]).output();
    assert!(!merge.unwrap().status.success());
    session.create("next", on("main")).unwrap();
    assert_eq!(reason(session.switch("topic", None)), "Finish the merge first");
    assert_eq!(reason(session.switch("fix", Some(on("main")))), "Finish the merge first");
    // The conflicts of a stash come without a merge.
    session.git(&["merge", "--quit"]);
    assert_eq!(reason(session.switch("topic", None)), "Solve the conflicts in a first");
    session.git(&["reset", "--quiet", "--hard"]);

    session.git(&["switch", "--quiet", "--orphan", "empty"]);
    session.write("a", "mine\n");
    session.git(&["add", "a"]);
    let expected = "Commit the staged changes first, because empty does not have a commit yet";
    assert_eq!(reason(session.switch("topic", None)), expected);
    assert_eq!(session.read("a"), "mine\n");
}

#[test]
fn a_step_with_a_branch_needs_trust_and_the_list_does_not() {
    let mut session = Session::without_trust();
    session.commit(&[("a", "1\n")]);
    session.git(&["branch", "topic"]);
    let ran = session.path("ran");
    let hook = format!("#!/bin/sh\necho > '{}'\n", ran.display());
    for name in ["post-checkout", "reference-transaction"] {
        write_program(&session.path(&format!(".git/hooks/{name}")), &hook);
    }
    assert_eq!(session.branches().list.len(), 2);
    let commit = session.id("topic");
    let _ = fs::remove_file(&ran);
    let deleted = DeletedBranch { name: "x".into(), commit: commit.clone(), settings: Vec::new() };
    for step in [
        GitStep::Switch(Switch { to: "topic".into(), start: None, stashes: false }),
        GitStep::CreateBranch { name: "new".into(), start: on("main") },
        GitStep::RenameBranch { from: "topic".into(), to: "new".into() },
        GitStep::DeleteBranch { name: "topic".into(), commit, is_sure: false },
        GitStep::RestoreBranch(deleted),
    ] {
        let problem = session.branch(step).unwrap_err();
        assert!(matches!(problem, Problem::NotTrusted { .. }), "{problem:?}");
    }
    assert!(!ran.exists());
}

/// Git has switched already when this hook runs.
#[test]
fn a_hook_after_a_switch_can_only_complain() {
    let mut session = with_topic();
    let hook = session.path(".git/hooks/post-checkout");
    write_program(&hook, "#!/bin/sh\necho 'Run the setup:'\necho make\nexit 1\n");
    let problem = session.switch("topic", None).unwrap_err();
    let Problem::GitFailed { reason, output, is_clear: false } = problem else {
        panic!("{problem:?}")
    };
    assert_eq!(reason, "Switched to topic, but a hook has failed: Run the setup");
    assert_eq!(output, "Run the setup:\nmake");
    assert_eq!(session.current(), "topic");
}
