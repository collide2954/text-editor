//! Steps that have stopped before their end, such as a merge with conflicts, and the ways to go on.

use std::process::Command;

use text_editor_protocol::{
    Answer, Combine, Combined, GitStep, LastCommit, Problem, Resumed, StepKind, StopAct, Stopped,
};

use super::remote::Pair;
use super::{Session, write_program};

use StopAct::{Abort, Continue, Skip};

pub fn reason(result: Result<Resumed, Problem>) -> String {
    match result {
        Err(Problem::System(reason) | Problem::GitFailed { reason, .. }) => reason,
        other => panic!("{other:?}"),
    }
}

pub fn conflicts(paths: &[&str]) -> Resumed {
    Resumed::Conflicts { paths: paths.iter().map(|path| (*path).to_owned()).collect() }
}

impl Session {
    pub fn stopped(&mut self) -> Option<Stopped> {
        self.look(&[]).stopped
    }

    /// The branch or the commit that a merge in progress brings in.
    pub fn merges(&mut self) -> Option<String> {
        self.stopped().filter(|own| own.kind == StepKind::Merge)?.other
    }

    /// Goes on with the step that has stopped.
    fn resume(&mut self, act: StopAct) -> Result<Resumed, Problem> {
        let stopped = self.stopped().unwrap();
        match self.step(GitStep::Resume { stopped, act })? {
            Answer::Resumed { done, .. } => Ok(done),
            other => panic!("{other:?}"),
        }
    }

    /// Runs a command of Git that stops with a conflict.
    pub fn stop(&self, arguments: &[&str]) {
        let mut git = Command::new("git");
        let output = git.arg("-C").arg(self.folder.path()).args(arguments).output().unwrap();
        assert!(!output.status.success(), "{arguments:?}: {output:?}");
    }

    pub fn solve(&self, name: &str, text: &str) {
        self.write(name, text);
        self.git(&["add", name]);
    }

    fn titles_of(&self, range: &str) -> Vec<String> {
        let list = self.git(&["log", "--format=%s", range]);
        list.lines().map(str::to_owned).collect()
    }
}

/// Two branches with a common commit. `topic` has three commits, and the first and the last of them
/// conflict with the one of `main`, which is the current branch.
pub fn divided() -> Session {
    let session = Session::new(&[("a", "1\n2\n3\n"), ("b", "1\n"), ("c", "1\n")]);
    session.git(&["switch", "--quiet", "--create", "topic"]);
    session.commit_file("a", "one\n2\n3\n");
    session.commit_file("b", "2\n");
    session.commit_file("a", "one\n2\nthree\n");
    session.git(&["switch", "--quiet", "main"]);
    session.commit_file("a", "uno\n2\ntres\n");
    session
}

#[test]
fn a_merge_goes_back_to_its_start() {
    let mut session = divided();
    let head = session.id("HEAD");
    assert_eq!(session.stopped(), None);
    session.write("c", "2\n");
    session.stop(&["merge", "topic"]);
    let other = Some("topic".into());
    let own = Stopped { kind: StepKind::Merge, other, branch: None, commit: None, progress: None };
    assert_eq!(session.stopped(), Some(own.clone()));
    // A commit finishes a merge.
    assert_eq!(session.resume(Skip), Err(Problem::BadChange));
    session.solve("a", "both\n");
    assert_eq!(session.resume(Continue), Err(Problem::BadChange));
    session.write("a", "later\n");
    let expected = "Stage or discard the unstaged changes in a first";
    assert_eq!(reason(session.resume(Abort)), expected);
    session.git(&["add", "a"]);
    assert_eq!(session.resume(Abort), Ok(Resumed::Finished));
    assert_eq!((session.id("HEAD"), session.stopped()), (head, None));
    // The other changes stay.
    assert_eq!((session.read("a").as_str(), session.status().as_str()), ("uno\n2\ntres\n", " M c"));
    let step = GitStep::Resume { stopped: own, act: Abort };
    assert_eq!(session.step(step), Err(Problem::Outdated));
}

#[test]
fn a_rebase_goes_on_after_each_conflict() {
    let mut session = divided();
    session.git(&["switch", "--quiet", "topic"]);
    session.stop(&["rebase", "main"]);
    let commit = |name: &str| {
        let id = session.git(&["rev-parse", "--short", name]).trim().to_owned();
        Some(LastCommit { id, title: "Change a".into() })
    };
    let first = Stopped {
        kind: StepKind::Rebase,
        other: Some("main".into()),
        branch: Some("topic".into()),
        commit: commit("topic~2"),
        progress: Some((1, 3)),
    };
    let last = Stopped { commit: commit("topic"), progress: Some((3, 3)), ..first.clone() };
    assert_eq!(session.stopped(), Some(first));
    assert_eq!(session.look(&[]).branch, None);
    assert_eq!(reason(session.resume(Continue)), "Solve the conflicts in a first");
    session.write("a", "one and uno\n2\ntres\n");
    assert_eq!(reason(session.resume(Continue)), "The conflicts in a are not staged yet");
    session.git(&["add", "a"]);
    session.write("c", "2\n");
    let expected = "Stage or discard the changes in c first";
    assert_eq!(reason(session.resume(Continue)), expected);
    session.git(&["restore", "c"]);
    assert_eq!(session.resume(Continue), Ok(conflicts(&["a"])));
    assert_eq!(session.stopped(), Some(last));
    session.solve("a", "one and uno\n2\nthree and tres\n");
    assert_eq!(session.resume(Continue), Ok(Resumed::Finished));
    let state = session.look(&[]);
    assert_eq!((state.stopped, state.branch.as_deref()), (None, Some("topic")));
    assert_eq!(session.titles_of("main..topic"), ["Change a", "Change b", "Change a"]);
    assert_eq!(session.git(&["log", "-1", "--format=%an"]), "Test\n");
}

#[test]
fn a_rebase_leaves_a_commit_out_or_goes_back() {
    let mut session = divided();
    session.git(&["switch", "--quiet", "topic"]);
    let topic = session.id("topic");
    for kind in ["--merge", "--apply"] {
        session.stop(&["rebase", kind, "main"]);
        let own = session.stopped().unwrap();
        assert_eq!((own.kind, own.progress), (StepKind::Rebase, Some((1, 3))), "{kind}");
        assert_eq!((own.other.as_deref(), own.branch.as_deref()), (Some("main"), Some("topic")));
        assert_eq!(session.resume(Skip), Ok(conflicts(&["a"])), "{kind}");
        assert_eq!(session.resume(Abort), Ok(Resumed::Finished), "{kind}");
        assert_eq!((session.id("topic"), session.status()), (topic.clone(), String::new()));
        assert_eq!(session.look(&[]).branch.as_deref(), Some("topic"));
    }
    session.stop(&["rebase", "main"]);
    // The first commit then has the same text as `main`, so Git leaves it out.
    session.solve("a", "uno\n2\ntres\n");
    assert_eq!(session.resume(Continue), Ok(conflicts(&["a"])));
    assert_eq!(session.resume(Skip), Ok(Resumed::Finished));
    assert_eq!(session.titles_of("main..topic"), ["Change b"]);
}

#[test]
fn a_pull_with_conflicts_goes_on_or_back() {
    let mut pair = Pair::new(&[("a", "1\n"), ("b", "1\n")]);
    pair.other_pushes("a", "theirs\n", "main");
    pair.session.commit_file("b", "2\n");
    pair.session.commit_file("a", "mine\n");
    let start = pair.session.id("HEAD");
    let paths = vec!["a".to_owned()];
    for how in [Combine::Merge, Combine::Rebase] {
        let stopped = pair.session.pull("main", Some(how));
        assert_eq!(stopped, Ok(Combined::Conflicts { how, paths: paths.clone() }));
        assert_eq!(pair.session.stopped().unwrap().other.as_deref(), Some("origin/main"));
        assert_eq!(pair.session.resume(Abort), Ok(Resumed::Finished), "{how:?}");
        assert_eq!(
            (pair.session.id("main"), pair.session.status()),
            (start.clone(), String::new())
        );
    }
    pair.session.pull("main", Some(Combine::Merge)).unwrap();
    // The name of the branch is above its version, and not the hash.
    let text = "<<<<<<< HEAD\nmine\n=======\ntheirs\n>>>>>>> origin/main\n";
    assert_eq!(pair.session.read("a"), text);
    pair.session.resume(Abort).unwrap();
    pair.session.pull("main", Some(Combine::Rebase)).unwrap();
    pair.session.solve("a", "both\n");
    assert_eq!(pair.session.resume(Continue), Ok(Resumed::Finished));
    assert_eq!(pair.session.titles_of("origin/main..main"), ["Change a", "Change b"]);
}

#[test]
fn other_steps_go_on_and_back() {
    let mut session = divided();
    let head = session.id("HEAD");
    session.stop(&["cherry-pick", "main..topic"]);
    let own = session.stopped().unwrap();
    let title = own.commit.as_ref().map(|own| own.title.as_str());
    assert_eq!((own.kind, title), (StepKind::CherryPick, Some("Change a")));
    session.solve("a", "uno\n2\ntres\n");
    let expected = "Nothing is staged, so the commit would be empty. r s skips it";
    assert_eq!(reason(session.resume(Continue)), expected);
    session.solve("a", "one\n2\ntres\n");
    // The user can also commit, and the list of the other commits is then still there.
    session.git(&["commit", "--quiet", "-m", "Own"]);
    let own = session.stopped().unwrap();
    assert_eq!((own.kind, own.commit), (StepKind::CherryPick, None));
    assert_eq!(session.resume(Continue), Ok(conflicts(&["a"])));
    assert_eq!(session.resume(Skip), Ok(Resumed::Finished));
    assert_eq!(session.titles_of(&format!("{head}..HEAD")), ["Change b", "Own"]);

    let head = session.id("HEAD");
    session.stop(&["revert", "--no-edit", "topic"]);
    assert_eq!(session.stopped().unwrap().kind, StepKind::Revert);
    assert_eq!(session.resume(Abort), Ok(Resumed::Finished));
    assert_eq!((session.id("HEAD"), session.stopped()), (head, None));

    let patches = session.git(&["format-patch", "--stdout", "main~..topic"]);
    session.write(".git/patches", patches);
    session.stop(&["am", "--quiet", ".git/patches"]);
    let own = session.stopped().unwrap();
    assert_eq!((own.kind, own.progress), (StepKind::Mails, Some((1, 3))));
    assert_eq!(session.resume(Abort), Ok(Resumed::Finished));
    assert_eq!(session.stopped(), None);
}

#[test]
fn a_step_stops_again_for_a_hook_or_for_its_plan() {
    let mut session = divided();
    session.git(&["switch", "--quiet", "topic"]);
    session.stop(&["-c", "sequence.editor=echo break >>", "rebase", "--interactive", "main"]);
    session.solve("a", "one and uno\n2\ntres\n");
    let hook = session.path(".git/hooks/prepare-commit-msg");
    write_program(&hook, "#!/bin/sh\necho 'No ticket'\nexit 1\n");
    let expected = "Not continued. A hook or Git stopped it: No ticket";
    assert_eq!(reason(session.resume(Continue)), expected);
    assert_eq!(session.stopped().unwrap().progress, Some((1, 4)));
    std::fs::remove_file(hook).unwrap();
    assert_eq!(session.resume(Continue), Ok(conflicts(&["a"])));
    session.solve("a", "one and uno\n2\nthree and tres\n");
    assert_eq!(session.resume(Continue), Ok(Resumed::Stopped));
    assert_eq!(session.resume(Continue), Ok(Resumed::Finished));
}

#[test]
fn a_stopped_step_waits_for_the_trust() {
    let mut session = Session::without_trust();
    session.commit(&[("a", "1\n")]);
    session.git(&["branch", "topic"]);
    session.commit_file("a", "2\n");
    session.git(&["switch", "--quiet", "topic"]);
    session.commit_file("a", "3\n");
    session.stop(&["merge", "main"]);
    assert_eq!(session.merges().as_deref(), Some("main"));
    let result = session.resume(Abort);
    assert!(matches!(result, Err(Problem::NotTrusted { .. })), "{result:?}");
}
