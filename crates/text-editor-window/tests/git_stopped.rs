//! The keys for a merge or a rebase that has stopped, against a list of calls in place of a host.
#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod session;

use session::{Session, line};
use text_editor_protocol::{
    Answer, Area, Call, ChangeState, ChangedFile, CommitContent, Draft, FileId, GitStep,
    LastCommit, Problem, Repository, Resumed, StepKind, StopAct, Stopped,
};

fn stopped(kind: StepKind) -> Stopped {
    let is_rebase = kind == StepKind::Rebase;
    let has_other = is_rebase || kind == StepKind::Merge;
    Stopped {
        kind,
        other: has_other.then(|| "origin/main".into()),
        branch: is_rebase.then(|| "topic".into()),
        commit: (kind != StepKind::Merge)
            .then(|| LastCommit { id: "26f35a1".into(), title: "Three".into() }),
        progress: is_rebase.then_some((2, 3)),
    }
}

fn repository(stopped: Option<Stopped>) -> Repository {
    let conflict = ChangedFile {
        area: Area::Unstaged,
        path: "a.txt".into(),
        state: ChangeState::Conflict { has_marks: true },
        id: 1,
        diff: None,
    };
    Repository {
        folder: "/work".into(),
        branch: Some("main".into()),
        last: Some(LastCommit { id: "1234567".into(), title: "Start".into() }),
        files: vec![conflict],
        stopped,
        ..Repository::default()
    }
}

/// Gives the last request for the state of the repository its answer.
fn refresh(session: &mut Session, stopped: Option<Stopped>) {
    let call = session.last(|call| matches!(call, Call::Repository { .. }));
    session.reply(call, Ok(Answer::Repository(Box::new(repository(stopped)))));
}

fn status(kind: Option<StepKind>) -> Session {
    let mut session = Session::new();
    session.open(FileId(0), "/work/a.txt", "one\n");
    session.press("C-x g");
    refresh(&mut session, kind.map(stopped));
    session
}

fn head(session: &mut Session) -> Vec<String> {
    session.editor.screen(40, 80).rows[1..3].iter().map(line).collect()
}

fn last(session: &Session) -> &Call {
    &session.calls.last().unwrap().call
}

fn resume(kind: StepKind, act: StopAct) -> Call {
    let step = GitStep::Resume { stopped: stopped(kind), act };
    Call::Git { folder: "/work".into(), step }
}

fn answer(session: &mut Session, result: Result<Resumed, Problem>) {
    let call = session.last(|call| matches!(call, Call::Git { .. }));
    session.reply(call, result.map(Answer::Resumed));
}

fn label(session: &Session) -> &str {
    &session.editor.prompt().unwrap().label
}

#[test]
fn a_stopped_step_has_a_line_with_its_keys() {
    let keys = "          r r continues, r s skips the commit, r a aborts";
    let rebase = "Rebasing: topic  onto origin/main, commit 2 of 3, 26f35a1 Three";
    for (kind, expected) in [
        (
            StepKind::Merge,
            ["Merging:  origin/main", "          m m commits the merge, m a aborts it"],
        ),
        (StepKind::Rebase, [rebase, keys]),
        (StepKind::CherryPick, ["Picking:  26f35a1 Three", keys]),
        (StepKind::Revert, ["Reverting: 26f35a1 Three", keys]),
    ] {
        assert_eq!(head(&mut status(Some(kind))), expected);
    }
    let mut session = status(None);
    let own = Stopped { commit: None, ..stopped(StepKind::CherryPick) };
    session.press("g");
    refresh(&mut session, Some(own));
    assert_eq!(head(&mut session)[0], "Picking:  the next commit");
}

#[test]
fn a_merge_ends_with_a_commit_or_goes_back() {
    let mut session = status(Some(StepKind::Merge));
    session.press("m m");
    let content = CommitContent::Staged;
    assert_eq!(last(&session), &Call::Draft { folder: "/work".into(), content });
    let draft = Draft { message: "Merge origin/main".into(), ..Draft::default() };
    session.answer(Ok(Answer::Draft(draft)));
    assert_eq!(session.editor.name(), "*commit*");
    session.press("C-c C-k r s");
    assert_eq!(session.editor.message(), "A merge cannot skip a commit. m a aborts it");
    session.press("z z");
    assert_eq!(session.editor.message(), "Finish the merge first");

    let count = session.calls.len();
    for keys in ["m a", "r a"] {
        session.press(keys);
        let question = "Abort the merge of origin/main? This discards the solved conflicts. (y/n) ";
        assert_eq!(label(&session), question);
        session.press("n");
    }
    assert_eq!(session.calls.len(), count);
    session.press("m a y");
    assert_eq!(last(&session), &resume(StepKind::Merge, StopAct::Abort));
    answer(&mut session, Ok(Resumed::Finished));
    assert_eq!(session.editor.message(), "Aborted the merge of origin/main");
}

#[test]
fn a_rebase_continues_skips_or_goes_back() {
    let mut session = status(Some(StepKind::Rebase));
    session.press("r r");
    assert_eq!(last(&session), &resume(StepKind::Rebase, StopAct::Continue));
    answer(&mut session, Ok(Resumed::Conflicts { paths: vec!["a.txt".into(), "b".into()] }));
    let message = "The rebase has conflicts in a.txt and b. Solve and stage them, then press r r";
    assert_eq!(session.editor.message(), message);
    session.press("m m");
    answer(&mut session, Ok(Resumed::Stopped));
    assert_eq!(session.editor.message(), "The rebase has stopped again. r r continues");
    session.press("r r");
    answer(&mut session, Ok(Resumed::Finished));
    let message = "Finished the rebase of topic onto origin/main";
    assert_eq!(session.editor.message(), message);
    session.press("r r");
    answer(&mut session, Err(Problem::Outdated));
    let message = "The repository is different now. Nothing has changed, try again";
    assert_eq!(session.editor.message(), message);

    session.press("r s");
    let question = "Skip 26f35a1 Three? The branch then lacks its changes. (y/n) ";
    assert_eq!(label(&session), question);
    session.press("y");
    assert_eq!(last(&session), &resume(StepKind::Rebase, StopAct::Skip));
    session.press("r a");
    let question = "Abort the rebase of topic onto origin/main? This discards all changes in tracked files. (y/n) ";
    assert_eq!(label(&session), question);
    session.press("y");
    assert_eq!(last(&session), &resume(StepKind::Rebase, StopAct::Abort));
}

#[test]
fn unsaved_text_needs_an_answer_before_a_rebase_goes_on() {
    let mut session = status(Some(StepKind::Rebase));
    session.press("C-x b a RET");
    session.write("new ");
    session.press("C-x g");
    refresh(&mut session, Some(stopped(StepKind::Rebase)));
    session.press("r r");
    let question =
        "a.txt has unsaved text. Continue the rebase after a save (s) or without one (w)? ";
    assert_eq!(label(&session), question);
    session.press("w");
    assert_eq!(last(&session), &resume(StepKind::Rebase, StopAct::Continue));
}

#[test]
fn the_keys_need_a_stopped_step() {
    let mut session = status(None);
    let count = session.calls.len();
    for keys in ["m m", "m a", "r r", "r s", "r a"] {
        session.press(keys);
        assert_eq!(session.editor.message(), "No merge and no rebase waits here", "{keys}");
    }
    assert_eq!((session.calls.len(), session.editor.prompt()), (count, None));
}
