//! The keys for a merge or a rebase that has stopped, against a list of calls in place of a host.
#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod session;

use session::{Session, line};
use text_editor_protocol::{
    Answer, Area, Call, ChangeState, ChangedFile, CommitContent, Discard, Draft, FileId, GitStep,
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
    refresh_with(session, stopped, &[]);
}

/// The same with changes of the user in some files.
fn refresh_with(session: &mut Session, stopped: Option<Stopped>, at_risk: &[&str]) {
    let at_risk = at_risk.iter().map(|path| (*path).to_owned()).collect();
    let call = session.last(|call| matches!(call, Call::Repository { .. }));
    let state = Repository { at_risk, ..repository(stopped) };
    session.reply(call, Ok(Answer::Repository(Box::new(state))));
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
    answer_with(session, result, None);
}

/// The same with a copy of the discarded changes in some files.
fn answer_with(session: &mut Session, result: Result<Resumed, Problem>, kept: Option<Discard>) {
    let call = session.last(|call| matches!(call, Call::Git { .. }));
    session.reply(call, result.map(|done| Answer::Resumed { done, kept }));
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
        assert_eq!(label(&session), "Abort the merge of origin/main? (y/n) ");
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
    assert_eq!(label(&session), "Abort the rebase of topic onto origin/main? (y/n) ");
    session.press("y");
    assert_eq!(last(&session), &resume(StepKind::Rebase, StopAct::Abort));
}

#[test]
fn the_questions_name_the_files_that_lose_changes() {
    let mut session = status(Some(StepKind::Rebase));
    session.press("g");
    let at_risk = ["Cargo.toml", "src/a.rs"];
    refresh_with(&mut session, Some(stopped(StepKind::Rebase)), &at_risk);
    session.press("r s");
    let question = "Skip 26f35a1 and discard the changes in Cargo.toml and src/a.rs? (y/n) ";
    assert_eq!(label(&session), question);
    session.press("n r a");
    let question = "Abort the rebase and discard the changes in Cargo.toml and src/a.rs? (y/n) ";
    assert_eq!(label(&session), question);
}

#[test]
fn discarded_text_comes_back_after_an_abort_or_a_skip() {
    let kept =
        |id: &str| Some(Discard { id: id.into(), paths: vec!["a.txt".into(), "b".into()], age: 0 });
    let back = |id: &str| {
        let step = GitStep::UndoDiscard { id: id.into() };
        Call::Git { folder: "/work".into(), step }
    };
    let mut session = status(Some(StepKind::Merge));
    session.press("m a y");
    answer_with(&mut session, Ok(Resumed::Finished), kept("1-1"));
    let message = "Aborted the merge of origin/main. C-/ brings the old text back";
    assert_eq!(session.editor.message(), message);
    session.press("C-/");
    assert_eq!(last(&session), &back("1-1"));
    session.answer(Ok(Answer::Restored { paths: vec!["a.txt".into(), "b".into()] }));
    assert_eq!(session.editor.message(), "Brought back a.txt and b");

    let mut session = status(Some(StepKind::Rebase));
    session.press("r s y");
    let next = Resumed::Conflicts { paths: vec!["a.txt".into()] };
    answer_with(&mut session, Ok(next), kept("1-1"));
    let message = "The rebase has conflicts in a.txt. C-/ brings the old text back";
    assert_eq!(session.editor.message(), message);
    refresh(&mut session, Some(stopped(StepKind::Rebase)));
    session.press("r s y");
    answer_with(&mut session, Ok(Resumed::Finished), kept("1-2"));
    let message = "Skipped 26f35a1 and finished the rebase. C-/ brings the old text back";
    assert_eq!(session.editor.message(), message);
    session.press("C-/");
    assert_eq!(last(&session), &back("1-2"));
    let place = "The old text stays here for 30 days after the discard:\n\n/data/1-2.patch";
    let reason = "a.txt is different now, so the old text does not fit";
    let problem =
        Problem::GitFailed { reason: reason.into(), output: place.into(), is_clear: false };
    session.answer(Err(problem));
    assert_eq!(session.editor.message(), reason);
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
