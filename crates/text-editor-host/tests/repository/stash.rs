//! The stash with its steps.

use std::fs;

use text_editor_protocol::{
    Answer, Area, ChangeState, GitStep, Problem, Stash, StashStep, Stashed, WholeCommit,
};

use super::{Session, lines, write_program};

fn reason(result: Result<Stashed, Problem>) -> String {
    match result {
        Err(Problem::System(reason) | Problem::GitFailed { reason, .. }) => reason,
        other => panic!("{other:?}"),
    }
}

impl Session {
    fn stash(&mut self, step: StashStep) -> Result<Stashed, Problem> {
        match self.step(GitStep::Stash(step))? {
            Answer::Stashed(done) => Ok(done),
            other => panic!("{other:?}"),
        }
    }

    fn save(&mut self, message: &str, with_untracked: bool) -> Result<Stashed, Problem> {
        self.stash(StashStep::Save { message: message.into(), with_untracked })
    }

    /// Saves the changes and returns them.
    fn saved(&mut self, message: &str, with_untracked: bool) -> Stash {
        match self.save(message, with_untracked) {
            Ok(Stashed::Saved(own)) => own,
            other => panic!("{other:?}"),
        }
    }

    fn apply(&mut self, own: &Stash) -> Result<Stashed, Problem> {
        self.stash(StashStep::Apply { id: own.id.clone(), drops: false })
    }

    fn pop(&mut self, own: &Stash) -> Result<Stashed, Problem> {
        self.stash(StashStep::Apply { id: own.id.clone(), drops: true })
    }

    fn titles(&mut self) -> Vec<String> {
        self.look(&[]).stashes.into_iter().map(|own| own.title).collect()
    }

    fn shown_stash(&mut self, own: &Stash) -> WholeCommit {
        let answer = self.step(GitStep::ShowStash { id: own.id.clone() });
        let Ok(Answer::Commit(commit)) = answer else { panic!("{answer:?}") };
        *commit
    }
}

#[test]
fn changes_go_into_the_stash_and_come_back_as_they_were() {
    let mut session = Session::new(&[("a", "1\n2\n"), ("b c", "1\r\n2"), ("gone", "0\n")]);
    assert_eq!((session.titles(), session.save("", false)), (vec![], Ok(Stashed::Nothing)));
    session.write("a", "one\n2\n");
    session.git(&["add", "a"]);
    session.write("a", "one\ntwo\n");
    session.write("b c", "1\r\n2\r\n3");
    session.write("\u{fc}\u{1f600}", b"\0\x01");
    session.git(&["add", "\u{fc}\u{1f600}"]);
    fs::remove_file(session.path("gone")).unwrap();
    session.write("untracked", "1\n");
    let before = session.status();
    let first = session.saved("Try a cache", false);
    assert_eq!(first.title, "On main: Try a cache");
    assert_eq!(first.id, session.id("stash@{0}"));
    assert_eq!(session.git(&["log", "-1", "--format=%ct", "stash"]).trim(), first.time.to_string());
    assert_eq!(session.status(), "?? untracked");
    assert_eq!(session.look(&[]).stashes, std::slice::from_ref(&first));

    assert_eq!(session.apply(&first), Ok(Stashed::Applied));
    assert_eq!((session.status(), session.titles().len()), (before.clone(), 1));
    assert_eq!(
        (session.staged("a").as_str(), session.read("a").as_str()),
        ("one\n2\n", "one\ntwo\n")
    );
    assert_eq!(fs::read(session.path("b c")).unwrap(), b"1\r\n2\r\n3");
    session.git(&["reset", "--quiet", "--hard"]);
    session.write("a", "1\n2\n3\n");
    let second = session.saved("", false);
    let title =
        format!("WIP on main: {} Start", session.git(&["rev-parse", "--short", "HEAD"]).trim());
    assert_eq!(session.titles(), [title.as_str(), "On main: Try a cache"]);

    assert_eq!(session.pop(&first), Ok(Stashed::Applied));
    assert_eq!((session.status(), session.titles()), (before, vec![title]));
    // The list of the window can be old.
    assert_eq!(session.pop(&first), Err(Problem::Outdated));
    let drop = StashStep::Drop { id: first.id };
    assert_eq!(session.stash(drop), Err(Problem::Outdated));
    assert_eq!(session.look(&[]).stashes, [second]);
}

#[test]
fn untracked_files_go_into_the_stash_on_request() {
    let mut session = Session::new(&[("a", "1\n"), (".gitignore", "ignored\n")]);
    session.write("new one", "1\n");
    session.write("folder/\u{e9}", "2");
    session.write("ignored", "3\n");
    let before = session.status();
    assert_eq!(session.save("", false), Ok(Stashed::Nothing));
    let own = session.saved("New files", true);
    assert_eq!((session.status().as_str(), session.path("folder").exists()), ("", false));
    assert_eq!(session.read("ignored"), "3\n");

    // Git would restore the other files, and then stop.
    session.write("new one", "mine\n");
    let expected = "The stash would overwrite new one. Move it away first";
    assert_eq!(reason(session.pop(&own)), expected);
    assert_eq!((session.status().as_str(), session.titles().len()), ("?? \"new one\"", 1));
    session.git(&["add", "new one"]);
    assert_eq!(reason(session.pop(&own)), expected);
    session.git(&["rm", "--quiet", "--force", "new one"]);
    assert_eq!(session.pop(&own), Ok(Stashed::Applied));
    assert_eq!((session.status(), session.read("folder/\u{e9}")), (before, "2".into()));
}

#[test]
fn a_stash_never_overwrites_other_changes() {
    let mut session = Session::new(&[("a", "1\n2\n3\n4\n5\n"), ("b", "1\n")]);
    session.write("a", "1\n2\n3\n4\nfive\n");
    session.write("new", "1\n");
    session.git(&["add", "new"]);
    let own = session.saved("Five", false);
    session.write("a", "one\n2\n3\n4\n5\n");
    session.write("b", "2\n");
    let expected =
        "Commit or discard your changes in a first, because the stash changes the same files";
    assert_eq!(reason(session.apply(&own)), expected);
    // Git can combine the changes with the staged ones.
    session.git(&["add", "a"]);
    session.write(".git/info/exclude", "new\n");
    session.write("new", "mine\n");
    let expected = "The stash would overwrite the untracked new. Move it away first";
    assert_eq!(reason(session.apply(&own)), expected);
    assert_eq!((session.read("new").as_str(), session.status().as_str()), ("mine\n", "M  a\n M b"));
    fs::remove_file(session.path("new")).unwrap();
    assert_eq!(session.apply(&own), Ok(Stashed::Applied));
    assert_eq!(session.read("a"), "one\n2\n3\n4\nfive\n");
    assert_eq!(session.staged("a"), "one\n2\n3\n4\n5\n");
    assert_eq!(session.status(), "MM a\n M b\nA  new");
}

#[test]
fn staged_changes_that_do_not_fit_come_back_unstaged() {
    let mut session = Session::new(&[("a", "1\n2\n3\n4\n5\n6\n7\n8\n")]);
    session.write("a", "1\n2\n3\nfour\n5\n6\n7\n8\n");
    session.git(&["add", "a"]);
    let own = session.saved("Four", false);
    session.write("a", "1\n2\n3\n4\n5\n6\nseven\n8\n");
    session.git(&["commit", "--quiet", "--all", "-m", "Seven"]);
    // Newer versions of Git have a setting for this.
    session.git(&["config", "stash.index", "true"]);
    assert_eq!(session.pop(&own), Ok(Stashed::Applied));
    assert_eq!(session.read("a"), "1\n2\n3\nfour\n5\n6\nseven\n8\n");
    assert_eq!((session.status().as_str(), session.titles().len()), (" M a", 0));
}

#[test]
fn a_conflict_keeps_the_stash() {
    let mut session = Session::new(&[("a", "1\n2\n"), ("b", "1\n")]);
    session.write("a", "one\n2\n");
    let own = session.saved("One", false);
    session.write("a", "uno\n2\n");
    session.git(&["commit", "--quiet", "--all", "-m", "Uno"]);
    assert_eq!(session.pop(&own), Ok(Stashed::Conflicts { paths: vec!["a".into()] }));
    assert_eq!(session.titles(), ["On main: One"]);
    let state = &session.look(&[]).files[0].state;
    assert_eq!(state, &ChangeState::Conflict { has_marks: true });
    let expected = "Solve the conflicts in a first";
    assert_eq!(reason(session.pop(&own)), expected);
    assert_eq!(reason(session.save("", false)), expected);
}

#[test]
fn a_dropped_stash_comes_back() {
    let mut session = Session::new(&[("a", "1\n")]);
    session.write("a", "2\n");
    let own = session.saved("Two", false);
    session.write("a", "3\n");
    session.saved("Three", false);
    let dropped = session.stash(StashStep::Drop { id: own.id.clone() });
    assert_eq!(
        (dropped, session.titles()),
        (Ok(Stashed::Dropped(own.clone())), vec!["On main: Three".into()])
    );
    assert_eq!(session.stash(StashStep::Restore(own.clone())), Ok(Stashed::Restored));
    assert_eq!(session.titles(), ["On main: Two", "On main: Three"]);
    assert_eq!(session.look(&[]).stashes[0], own);
    for (id, expected) in [
        ("0".repeat(40), Problem::System("Git no longer has these changes".into())),
        ("--quiet".into(), Problem::BadChange),
        ("HEAD".into(), Problem::BadChange),
    ] {
        let step = StashStep::Restore(Stash { id, ..own.clone() });
        assert_eq!(session.stash(step), Err(expected));
    }
}

#[test]
fn a_stash_shows_all_of_its_files() {
    let mut session = Session::new(&[("a", "1\n"), ("b", "1\n")]);
    session.write("a", "2\n");
    session.git(&["add", "a"]);
    session.write("a", "3\n");
    session.write("new", "1\n");
    let own = session.saved("All", true);
    let shown = session.shown_stash(&own);
    assert_eq!((shown.message.as_str(), shown.parents.len()), ("On main: All", 1));
    assert!(shown.commit.names.is_empty(), "{:?}", shown.commit.names);
    let files: Vec<_> = shown.files.iter().map(|file| (&*file.path, &file.state)).collect();
    assert_eq!(files, [("a", &ChangeState::Modified), ("new", &ChangeState::New)]);
    assert_eq!((lines(&shown.files[0]), lines(&shown.files[1])), (vec!["-1", "+3"], vec!["+1"]));
    let id = session.id("HEAD");
    assert_eq!(session.step(GitStep::ShowStash { id }), Err(Problem::BadChange));
}

#[test]
fn a_stash_refuses_what_git_would_lose() {
    let mut session = Session::empty();
    session.write("a", "1\n");
    session.git(&["add", "a"]);
    assert_eq!(reason(session.save("", false)), "main does not have a commit yet");
    session.git(&["commit", "--quiet", "-m", "Start"]);
    session.write("new", "1\n");
    session.git(&["add", "--intent-to-add", "new"]);
    let expected = "Stage the text of new first, because only the name is staged";
    assert_eq!(reason(session.save("", false)), expected);
    session.git(&["add", "new"]);
    session.git(&["commit", "--quiet", "-m", "New"]);

    // Git would forget the merge.
    session.git(&["switch", "--quiet", "--create", "topic", "HEAD~"]);
    session.commit_file("b", "1\n");
    session.git(&["merge", "--quiet", "--no-commit", "main"]);
    assert_eq!(reason(session.save("", false)), "Finish the merge first");
    assert_eq!(session.look(&[]).merges, Some("main".into()));
}

#[test]
fn a_look_at_the_stash_runs_nothing() {
    let mut session = Session::without_trust();
    session.commit(&[("a", "1\n")]);
    session.write("a", "2\n");
    let push = ["stash", "push", "--quiet", "--message", "Two"];
    session.git(&push);
    let ran = session.path("ran");
    let program = format!("#!/bin/sh\necho > '{}'\ncat\n", ran.display());
    write_program(&session.path(".git/run"), &program);
    session.write(".git/info/attributes", "* filter=own diff=own\n");
    for name in ["filter.own.clean", "filter.own.smudge", "diff.own.textconv"] {
        session.git(&["config", name, "sh .git/run"]);
    }
    let own = session.look(&[(Area::Unstaged, "a")]).stashes.remove(0);
    assert_eq!(own.title, "On main: Two");
    assert_eq!(lines(&session.shown_stash(&own).files[0]), ["-1", "+2"]);
    for step in [
        StashStep::Save { message: String::new(), with_untracked: false },
        StashStep::Apply { id: own.id.clone(), drops: false },
        StashStep::Drop { id: own.id.clone() },
        StashStep::Restore(own),
    ] {
        let result = session.stash(step);
        assert!(matches!(result, Err(Problem::NotTrusted { .. })), "{result:?}");
    }
    assert!(!ran.exists());
}
