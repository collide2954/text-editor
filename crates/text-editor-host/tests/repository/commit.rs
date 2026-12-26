//! Commits with the message from the window.

use std::fs;
use std::process::Command;

use text_editor_protocol::{Answer, Call, CommitContent, Draft, Problem};

use super::{Session, lines, run, shared, write_program};

use CommitContent::{Amended, Staged, Tracked};

impl Session {
    fn draft(&mut self, content: CommitContent) -> Result<Draft, Problem> {
        match self.ask(Call::Draft { folder: self.folder(), content })? {
            Answer::Draft(draft) => Ok(draft),
            other => panic!("{other:?}"),
        }
    }

    fn make(&mut self, content: CommitContent, id: u64, message: &str) -> Result<String, Problem> {
        let (folder, message) = (self.folder(), message.to_owned());
        match self.ask(Call::CommitDraft { folder, content, id, message })? {
            Answer::Committed { summary } => Ok(summary),
            other => panic!("{other:?}"),
        }
    }

    fn log(&self) -> String {
        self.git(&["log", "--format=%B%x00", "--reverse"])
    }
}

fn paths(draft: &Draft) -> Vec<&str> {
    draft.files.iter().map(|file| file.path.as_str()).collect()
}

fn said<T: std::fmt::Debug>(result: Result<T, Problem>) -> String {
    match result {
        Err(Problem::System(text)) => text,
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_commit_has_the_staged_changes_and_the_message() {
    let mut session = Session::empty();
    session.write("a", "1\n");
    session.write("b", "1\n");
    session.git(&["add", "a"]);
    let draft = session.draft(Staged).unwrap();
    assert_eq!((paths(&draft), draft.message.as_str()), (vec!["a"], ""));
    assert_eq!(lines(&draft.files[0]), ["+1"]);
    let summary = session.make(Staged, draft.id, "Add ü\n\n#1 is a part of it  \n\n\n").unwrap();
    assert!(summary.ends_with(" Add ü"), "{summary}");
    assert_eq!(session.log(), "Add ü\n\n#1 is a part of it\n\0\n");
    assert_eq!(session.status(), "?? b");
    assert_eq!(session.draft(Staged).unwrap().files, []);
}

#[test]
fn a_commit_of_all_tracked_files_leaves_new_ones_out() {
    let mut session = Session::new(&[("a", "1\n"), ("b", "1\n"), ("gone", "1\n")]);
    session.write("a", "2\n");
    session.write("b", "2\n");
    session.write("new", "1\n");
    session.git(&["add", "b"]);
    fs::remove_file(session.path("gone")).unwrap();
    let draft = session.draft(Tracked).unwrap();
    assert_eq!(paths(&draft), ["a", "b", "gone"]);
    session.make(Tracked, draft.id, "All").unwrap();
    assert_eq!(session.status(), "?? new");
}

#[test]
fn the_last_commit_changes_with_the_staged_changes() {
    let mut session = Session::empty();
    assert_eq!(said(session.draft(Amended)), "There is no commit yet");
    session.write("a", "1\n");
    session.git(&["add", "a"]);
    session.git(&["commit", "--quiet", "-m", "One", "-m", "More"]);
    session.write("b", "1\n");
    session.git(&["add", "b"]);
    let draft = session.draft(Amended).unwrap();
    assert_eq!((draft.message.as_str(), paths(&draft)), ("One\n\nMore", vec!["a", "b"]));
    assert_eq!(draft.pushed_to, None);
    session.make(Amended, draft.id, "Two").unwrap();
    assert_eq!((session.log().as_str(), session.status().as_str()), ("Two\n\0\n", ""));
    // Only the message changes.
    session.commit(&[("a", "2\n")]);
    let draft = session.draft(Amended).unwrap();
    assert_eq!((draft.message.as_str(), paths(&draft)), ("Start", vec!["a"]));
    session.make(Amended, draft.id, "Three").unwrap();
    assert_eq!(session.log(), "Two\n\0\nThree\n\0\n");
}

#[test]
fn a_pushed_commit_names_the_branch_on_the_server() {
    let server = tempfile::tempdir().unwrap();
    run(server.path(), &["init", "--quiet", "--bare", "-b", "main"]);
    let mut session = Session::new(&[("a", "1\n")]);
    session.git(&["remote", "add", "origin", server.path().to_str().unwrap()]);
    session.git(&["push", "--quiet", "origin", "main"]);
    session.git(&["remote", "set-head", "origin", "main"]);
    assert_eq!(session.draft(Amended).unwrap().pushed_to.as_deref(), Some("origin/main"));
    assert_eq!(session.draft(Staged).unwrap().pushed_to, None);
    session.commit(&[("a", "2\n")]);
    assert_eq!(session.draft(Amended).unwrap().pushed_to, None);
}

#[test]
fn a_commit_with_another_content_does_not_happen() {
    let mut session = Session::new(&[("a", "1\n")]);
    session.write("a", "2\n");
    session.git(&["add", "a"]);
    let draft = session.draft(Staged).unwrap();
    session.write("a", "3\n");
    session.git(&["add", "a"]);
    assert_eq!(session.make(Staged, draft.id, "Two"), Err(Problem::Outdated));
    let draft = session.draft(Tracked).unwrap();
    session.write("a", "4\n");
    assert_eq!(session.make(Tracked, draft.id, "Two"), Err(Problem::Outdated));
    let draft = session.draft(Staged).unwrap();
    session.git(&["commit", "--quiet", "-m", "Elsewhere"]);
    assert_eq!(session.make(Staged, draft.id, "Two"), Err(Problem::Outdated));
    assert_eq!(session.log(), "Start\n\0\nElsewhere\n\0\n");
}

#[test]
fn a_merge_ends_with_the_message_of_git() {
    let mut session = Session::new(&[("a", "1\n")]);
    session.git(&["checkout", "--quiet", "-b", "other"]);
    session.commit(&[("a", "2\n")]);
    session.git(&["checkout", "--quiet", "main"]);
    session.commit(&[("a", "3\n")]);
    let mut merge = Command::new("git");
    merge.arg("-C").arg(session.folder.path()).args(["merge", "other"]);
    assert!(!merge.output().unwrap().status.success());
    for content in [Staged, Tracked] {
        assert!(said(session.draft(content)).starts_with("Solve the conflicts"));
    }
    session.write("a", "3\n");
    session.git(&["add", "a"]);
    assert!(said(session.draft(Amended)).contains("during a merge"));
    let draft = session.draft(Staged).unwrap();
    // The side of the branch won, so the merge changes no file.
    assert_eq!((draft.message.as_str(), draft.files.len()), ("Merge branch 'other'", 0));
    session.make(Staged, draft.id, &draft.message).unwrap();
    assert_eq!(session.git(&["rev-list", "--count", "--merges", "HEAD"]), "1\n");
    assert_eq!(session.look(&[]).merges, None);
}

#[test]
fn a_template_of_the_user_starts_the_message() {
    let mut session = Session::new(&[("a", "1\n")]);
    session.write("template", "\nPart:\n\n# At most 50 characters\n");
    session.git(&["config", "commit.template", "template"]);
    assert_eq!(session.draft(Staged).unwrap().message, "Part:");
}

#[test]
fn a_hook_can_stop_a_commit_and_says_why() {
    let mut session = Session::new(&[("a", "1\n")]);
    let hook = session.path(".git/hooks/pre-commit");
    write_program(&hook, "#!/bin/sh\necho first line\necho second line >&2\nexit 1\n");
    session.write("a", "2\n");
    session.git(&["add", "a"]);
    let draft = session.draft(Staged).unwrap();
    let Err(Problem::GitFailed { reason, output, is_clear: false }) =
        session.make(Staged, draft.id, "Two")
    else {
        panic!("the hook has not stopped the commit")
    };
    assert_eq!(reason, "Not committed. A hook or Git stopped it: first line");
    assert_eq!(output, "first line\nsecond line");
    assert_eq!(session.status(), "M  a");
    write_program(&hook, "#!/bin/sh\nexit 1\n");
    let problem = session.make(Staged, draft.id, "Two").unwrap_err();
    let Problem::GitFailed { reason, .. } = problem else { panic!("{problem:?}") };
    assert_eq!(reason, "Not committed. A hook or Git stopped it without a message");
    write_program(&hook, "#!/bin/sh\nexit 0\n");
    session.make(Staged, draft.id, "Two").unwrap();
    assert_eq!(session.status(), "");
}

#[test]
fn a_commit_needs_trust_and_its_preview_does_not() {
    let mut session = Session::without_trust();
    session.commit(&[("a", "1\n")]);
    let ran = session.path("ran");
    let hook = format!("#!/bin/sh\necho > '{}'\n", ran.display());
    for name in ["pre-commit", "prepare-commit-msg", "commit-msg", "post-commit"] {
        write_program(&session.path(&format!(".git/hooks/{name}")), &hook);
    }
    session.write("a", "2\n");
    session.git(&["add", "a"]);
    let draft = session.draft(Staged).unwrap();
    let answer = session.make(Staged, draft.id, "Two");
    assert!(matches!(answer, Err(Problem::NotTrusted { program, .. }) if program == "Git"));
    assert!(!ran.exists());
    session.ask(shared::trust(session.folder.path())).unwrap();
    session.make(Staged, draft.id, "Two").unwrap();
    assert!(ran.exists());
}
