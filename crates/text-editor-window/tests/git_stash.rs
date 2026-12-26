//! The stash in the `*git*` buffer, against a list of calls in place of a host.
#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod session;

use session::{Session, line};
use text_editor_protocol::{
    Answer, Area, Call, ChangeState, ChangedFile, Commit, FileId, GitStep, LastCommit, Problem,
    Repository, Stash, StashStep, Stashed, WholeCommit,
};

use Area::{Unstaged, Untracked};

fn stash(digit: char, title: &str) -> Stash {
    Stash { id: digit.to_string().repeat(40), title: title.into(), time: 0 }
}

fn stashes() -> Vec<Stash> {
    vec![stash('b', "On main: Try a cache"), stash('a', "WIP on topic: 1234567 Start")]
}

fn repository(files: &[(Area, &str)], stashes: Vec<Stash>) -> Repository {
    let file = |(area, path): &(Area, &str)| ChangedFile {
        area: *area,
        path: (*path).into(),
        state: if *area == Untracked { ChangeState::New } else { ChangeState::Modified },
        id: 1,
        diff: None,
    };
    Repository {
        folder: "/work".into(),
        branch: Some("main".into()),
        last: Some(LastCommit { id: "1234567".into(), title: "Start".into() }),
        files: files.iter().map(file).collect(),
        stashes,
        ..Repository::default()
    }
}

/// Gives the last request for the state of the repository its answer.
fn refresh(session: &mut Session, repository: Repository) {
    let call = session.last(|call| matches!(call, Call::Repository { .. }));
    session.reply(call, Ok(Answer::Repository(Box::new(repository))));
}

fn status(files: &[(Area, &str)], stashes: Vec<Stash>) -> Session {
    let mut session = Session::new();
    session.open(FileId(0), "/work/a.txt", "one\n");
    session.press("C-x g");
    refresh(&mut session, repository(files, stashes));
    session
}

fn lines(session: &mut Session) -> Vec<String> {
    session.editor.screen(40, 80).rows.iter().map(line).collect()
}

/// The text of the line with the cursor.
fn here(session: &mut Session) -> String {
    let rows = session.editor.screen(40, 80).rows;
    line(rows.iter().find(|row| row.is_current).unwrap())
}

fn last(session: &Session) -> GitStep {
    match &session.calls.last().unwrap().call {
        Call::Git { folder, step } => {
            assert_eq!(folder, "/work");
            step.clone()
        }
        call => panic!("{call:?}"),
    }
}

fn answer(session: &mut Session, result: Result<Stashed, Problem>) {
    let call = session.last(|call| matches!(call, Call::Git { .. }));
    session.reply(call, result.map(Answer::Stashed));
}

fn label(session: &Session) -> &str {
    &session.editor.prompt().unwrap().label
}

fn save(message: &str, with_untracked: bool) -> GitStep {
    GitStep::Stash(StashStep::Save { message: message.into(), with_untracked })
}

fn apply(digit: char, drops: bool) -> GitStep {
    GitStep::Stash(StashStep::Apply { id: digit.to_string().repeat(40), drops })
}

#[test]
fn the_stash_is_a_folded_section() {
    let mut session = status(&[(Unstaged, "a.txt")], stashes());
    let expected = ["Head:     main  Start", "", "Unstaged changes (1)", "modified   a.txt", ""];
    assert_eq!(lines(&mut session)[..5], expected);
    assert_eq!(lines(&mut session)[5], "Stashes (2)\u{2026}");
    // `n` stops at a folded section, so that `TAB` can open it.
    session.press("n n TAB");
    let own = ["stash@{0}  On main: Try a cache", "stash@{1}  WIP on topic: 1234567 Start"];
    assert_eq!(lines(&mut session)[5..8], ["Stashes (2)", own[0], own[1]]);
    session.press("n n");
    assert_eq!(here(&mut session), own[1]);

    // The cursor stays at its stash, and the section stays open.
    let mut newer = stashes();
    newer.insert(0, stash('c', "On main: Later"));
    session.press("g");
    refresh(&mut session, repository(&[], newer));
    assert_eq!(here(&mut session), "stash@{2}  WIP on topic: 1234567 Start");
    session.press("s");
    assert_eq!(session.editor.message(), "No change here");
    // Another repository starts with a folded section again.
    session.press("g");
    let other = Repository { folder: "/other".into(), ..repository(&[], stashes()) };
    refresh(&mut session, other);
    assert!(lines(&mut session).contains(&"Stashes (2)\u{2026}".into()));
}

#[test]
fn the_changes_go_into_the_stash_with_a_message() {
    let mut session = status(&[(Unstaged, "a.txt")], Vec::new());
    session.press("z z");
    assert_eq!(label(&session), "Message for the stash: ");
    session.write("Try a cache");
    session.press("RET");
    assert_eq!(last(&session), save("Try a cache", false));
    let own = stash('b', "On main: Try a cache");
    answer(&mut session, Ok(Stashed::Saved(own)));
    let message = "The changes are in the stash. z p brings them back";
    assert_eq!(session.editor.message(), message);
    refresh(&mut session, repository(&[], stashes()));
    session.press("C-/");
    assert_eq!(last(&session), apply('b', true));
    answer(&mut session, Ok(Stashed::Applied));
    assert_eq!(session.editor.message(), "Brought the changes back");
    session.press("C-/");
    assert_eq!(last(&session), GitStep::LastDiscard);

    // Without a message, Git writes the title.
    session.press("z z");
    assert_eq!(session.editor.message(), "There are no changes for the stash");
    session.press("C-x b a RET");
    session.write("new ");
    session.press("C-x g");
    refresh(&mut session, repository(&[], Vec::new()));
    session.press("z z");
    assert_eq!(session.editor.message(), "a.txt has unsaved text. Save it first");
    session.press("C-x b a RET C-/ C-x g");
    refresh(&mut session, repository(&[(Unstaged, "sub")], Vec::new()));
    session.press("z z RET");
    assert_eq!(last(&session), save("", false));
    answer(&mut session, Ok(Stashed::Nothing));
    assert_eq!(session.editor.message(), "Git has found nothing for the stash");
    let count = session.calls.len();
    session.press("z z C-g");
    assert_eq!((session.calls.len(), session.editor.prompt()), (count, None));
}

#[test]
fn untracked_files_go_into_the_stash_after_an_answer() {
    let files = [(Untracked, "new"), (Untracked, "other"), (Unstaged, "a.txt")];
    let mut session = status(&files, Vec::new());
    let question = "Stash the changes in tracked files (t) or also 2 untracked files (u)? ";
    session.press("z z");
    assert_eq!(label(&session), question);
    session.press("t RET");
    assert_eq!(last(&session), save("", false));
    session.press("z z u x RET");
    assert_eq!(last(&session), save("x", true));

    session.press("g");
    refresh(&mut session, repository(&files[..1], Vec::new()));
    session.press("z z");
    assert_eq!(label(&session), "Stash the untracked new? (y/n) ");
    session.press("y RET");
    assert_eq!(last(&session), save("", true));

    session.press("g");
    let first = Repository { last: None, ..repository(&files, Vec::new()) };
    refresh(&mut session, first);
    session.press("z z");
    assert_eq!(session.editor.message(), "main does not have a commit yet");
}

#[test]
fn the_stash_at_the_cursor_or_one_from_a_list_is_applied() {
    let mut session = status(&[], stashes());
    session.press("z a");
    assert_eq!(label(&session), "Apply the stash: ");
    let pane = session.editor.screen(40, 80).documentation.unwrap();
    assert_eq!((pane.mode.name.as_str(), pane.height), ("*Completions*", 2));
    assert_eq!(
        (line(&pane.rows[0]), &*pane.details[0]),
        ("stash@{0}".into(), "On main: Try a cache")
    );
    session.write("TOPIC");
    session.press("RET");
    assert_eq!(last(&session), apply('a', false));
    answer(&mut session, Ok(Stashed::Applied));
    assert_eq!(session.editor.message(), "Applied stash@{1}, which stays in the stash");
    refresh(&mut session, repository(&[], stashes()));
    session.press("z p RET");
    assert_eq!(last(&session), apply('b', true));

    session.press("M-> TAB n n z p");
    assert_eq!(last(&session), apply('a', true));
    answer(&mut session, Ok(Stashed::Applied));
    assert_eq!(session.editor.message(), "Applied stash@{1} and removed it");
    session.press("z a");
    let paths = vec!["a.txt".into(), "b".into()];
    answer(&mut session, Ok(Stashed::Conflicts { paths }));
    let message = "The stash has conflicts in a.txt and b. Solve and stage them. The stash stays";
    assert_eq!(session.editor.message(), message);
    session.press("z a");
    answer(&mut session, Err(Problem::Outdated));
    let message = "The stash is different now. Nothing has changed, try again";
    assert_eq!(session.editor.message(), message);

    refresh(&mut session, repository(&[], Vec::new()));
    for keys in ["z a", "z p", "z k"] {
        session.press(keys);
        assert_eq!(
            (session.editor.message(), session.editor.prompt()),
            ("The stash is empty", None)
        );
    }
}

#[test]
fn a_dropped_stash_comes_back_with_an_undo() {
    let mut session = status(&[], stashes());
    let count = session.calls.len();
    session.press("z k RET");
    let question = "Drop stash@{0} On main: Try a cache? (y/n) ";
    assert_eq!(label(&session), question);
    session.press("n M-> TAB n k");
    assert_eq!((label(&session), session.calls.len()), (question, count));
    session.press("y");
    let drop = GitStep::Stash(StashStep::Drop { id: "b".repeat(40) });
    assert_eq!(last(&session), drop);
    let own = stashes().remove(0);
    answer(&mut session, Ok(Stashed::Dropped(own.clone())));
    assert_eq!(session.editor.message(), "Dropped stash@{0}. C-/ brings it back");
    refresh(&mut session, repository(&[], stashes().split_off(1)));
    session.press("C-/");
    assert_eq!(last(&session), GitStep::Stash(StashStep::Restore(own)));
    answer(&mut session, Ok(Stashed::Restored));
    assert_eq!(session.editor.message(), "Brought back On main: Try a cache");
}

#[test]
fn unsaved_text_needs_an_answer_before_the_stash() {
    let mut session = status(&[(Unstaged, "a.txt")], stashes());
    session.press("C-x b a RET");
    session.write("new ");
    session.press("C-x g");
    refresh(&mut session, repository(&[(Unstaged, "a.txt")], stashes()));
    session.press("z z x RET");
    let question =
        "a.txt has unsaved text. Stash the changes after a save (s) or without one (w)? ";
    assert_eq!(label(&session), question);
    session.press("s");
    session.answer(Err(Problem::NoServer));
    assert!(matches!(session.calls.last().unwrap().call, Call::Save { .. }));
    session.answer(Ok(Answer::Done));
    assert_eq!(last(&session), save("x", false));

    session.press("C-x b a RET");
    session.write("more ");
    session.press("C-x g");
    refresh(&mut session, repository(&[], stashes()));
    session.press("z p RET");
    let question = "a.txt has unsaved text. Apply the stash after a save (s) or without one (w)? ";
    assert_eq!(label(&session), question);
    session.press("w");
    assert_eq!(last(&session), apply('b', true));
}

#[test]
fn a_stash_shows_its_changes_in_the_pane() {
    let mut session = status(&[], stashes());
    session.press("M-> TAB n RET");
    assert_eq!(last(&session), GitStep::ShowStash { id: "b".repeat(40) });
    let commit = Commit {
        id: "b".repeat(40),
        short: "bbbbbbb".into(),
        title: "On main: Try a cache".into(),
        author: "Test".into(),
        time: 0,
        names: Vec::new(),
    };
    let whole = WholeCommit {
        message: commit.title.clone(),
        commit,
        mail: "test@example.com".into(),
        committer: None,
        parents: vec!["1234567".into()],
        files: Vec::new(),
    };
    let call = session.last(|call| matches!(call, Call::Git { .. }));
    session.reply(call, Ok(Answer::Commit(Box::new(whole))));
    let pane = session.editor.screen(40, 80).documentation.unwrap();
    assert_eq!(pane.mode.name, "*git show*");
    let text: Vec<_> = pane.rows.iter().map(line).collect();
    assert!(text.contains(&"On main: Try a cache".into()), "{text:?}");
    // The open pane follows the cursor.
    session.press("C-x o n");
    assert_eq!(last(&session), GitStep::ShowStash { id: "a".repeat(40) });
}
