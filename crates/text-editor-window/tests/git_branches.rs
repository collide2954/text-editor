//! The branches in the `*git*` buffer, against a list of calls in place of a host.
#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod session;

use session::{Session, line};
use text_editor_protocol::{
    Answer, Branch, Branched, Branches, Call, DeletedBranch, FileId, GitStep, Problem, Project,
    RemoteBranch, Repository, Start, Switch,
};

/// An editor with a file and with `*git*` for the branch `main`.
fn status() -> Session {
    let mut session = Session::new();
    session.open(FileId(0), "/work/a.txt", "one\n");
    session.press("C-x g");
    refresh(&mut session);
    session
}

/// Gives the last request for the state of the repository its answer.
fn refresh(session: &mut Session) {
    let call = session.last(|call| matches!(call, Call::Repository { .. }));
    let branch = Some("main".into());
    let repository = Repository { folder: "/work".into(), branch, ..Repository::default() };
    session.reply(call, Ok(Answer::Repository(Box::new(repository))));
}

fn branch(name: &str, commit: &str) -> Branch {
    let server = name
        .strip_prefix("origin/")
        .map(|branch| RemoteBranch { remote: "origin".into(), branch: branch.into() });
    let upstream = (name == "topic").then(|| "origin/topic".into());
    Branch {
        name: name.into(),
        server,
        commit: commit.into(),
        title: format!("Add {commit}"),
        upstream,
    }
}

/// The current branch is `main`, and `mainframe` has newer commits.
fn branches() -> Branches {
    Branches {
        current: Some("main".into()),
        commit: Some("m1".into()),
        list: vec![
            branch("topic", "t1"),
            branch("topic/old", "o1"),
            branch("main", "m1"),
            branch("origin/topic", "t1"),
            branch("origin/fix", "f1"),
        ],
    }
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

/// Gives the last step its answer.
fn answer(session: &mut Session, result: Result<Branched, Problem>) {
    let call = session.last(|call| matches!(call, Call::Git { .. }));
    session.reply(call, result.map(Answer::Branched));
}

/// Presses keys that ask for the branches first, and gives the answer.
fn ask(session: &mut Session, keys: &str, branches: Branches) {
    session.press(keys);
    assert_eq!(last(session), GitStep::Branches);
    let call = session.calls.last().unwrap().id;
    session.reply(call, Ok(Answer::Branches(Box::new(branches))));
}

fn label(session: &Session) -> &str {
    &session.editor.prompt().unwrap().label
}

fn offers(session: &Session) -> Vec<String> {
    session.editor.offers().into_iter().map(|(name, _)| name).collect()
}

fn switch(to: &str) -> Switch {
    Switch { to: to.into(), start: None, stashes: false }
}

const SWITCHED: Result<Branched, Problem> = Ok(Branched::Switched { is_stashed: false });

#[test]
fn a_switch_offers_the_other_branches() {
    let mut session = status();
    ask(&mut session, "b b", branches());
    assert_eq!(label(&session), "Switch to: ");
    // `topic` is on the server too, but a switch to that one would lead to the same branch.
    assert_eq!(offers(&session), ["topic", "topic/old", "origin/fix"]);
    let pane = session.editor.screen(40, 80).documentation.unwrap();
    assert_eq!((pane.mode.name.as_str(), pane.height), ("*Completions*", 3));
    assert_eq!(line(&pane.rows[0]), "topic");
    assert_eq!(pane.details[0], "origin/topic  Add t1");
    session.press("RET");
    assert_eq!(last(&session), GitStep::Switch(switch("topic")));
    answer(&mut session, SWITCHED);
    assert_eq!(session.editor.message(), "Switched to topic");
    assert!(matches!(session.calls.last().unwrap().call, Call::Repository { .. }));

    ask(&mut session, "b b", branches());
    session.write("nothing");
    session.press("RET");
    assert_eq!(session.editor.message(), "No branch matches nothing");
    // A branch on a server gets a local one that follows it.
    ask(&mut session, "b b", branches());
    session.write("fix");
    session.press("RET");
    let start = Some(Start::Remote { name: "origin/fix".into(), follows: true });
    assert_eq!(last(&session), GitStep::Switch(Switch { start, ..switch("fix") }));
}

#[test]
fn the_whole_name_of_a_branch_wins_over_a_longer_one() {
    let mut session = status();
    let list = vec![branch("old-main", "o1"), branch("mainframe", "n1"), branch("main", "m1")];
    let own = Branches { current: Some("topic".into()), commit: Some("t1".into()), list };
    // The keys before the answer count.
    session.press("b b m a i n RET");
    assert_eq!(last(&session), GitStep::Branches);
    let call = session.calls.last().unwrap().id;
    session.reply(call, Ok(Answer::Branches(Box::new(own.clone()))));
    assert_eq!(last(&session), GitStep::Switch(switch("main")));
    ask(&mut session, "b b", own);
    session.write("main");
    assert_eq!(offers(&session), ["main", "mainframe", "old-main"]);
}

#[test]
fn unsaved_text_needs_an_answer_before_a_switch() {
    let mut session = status();
    session.press("C-x b a RET");
    session.write("new ");
    session.open(FileId(1), "/elsewhere/b.txt", "two\n");
    session.write("text");
    session.press("C-x g");
    refresh(&mut session);
    let choose = |session: &mut Session| {
        ask(session, "b b", branches());
        session.press("RET");
        let question = "a.txt has unsaved text. Switch after a save (s) or without one (w)? ";
        assert_eq!(label(session), question);
    };
    choose(&mut session);
    session.press("w");
    assert_eq!(last(&session), GitStep::Switch(switch("topic")));
    answer(&mut session, SWITCHED);
    refresh(&mut session);

    choose(&mut session);
    let count = session.calls.len();
    session.press("C-g");
    assert_eq!(session.calls.len(), count);

    choose(&mut session);
    session.press("s");
    session.answer(Err(Problem::NoServer));
    let save = session.calls.last().unwrap().clone();
    assert!(matches!(save.call, Call::Save { file: FileId(0), .. }), "{save:?}");
    session.reply(save.id, Err(Problem::System("The disk is full".into())));
    assert_eq!((session.editor.message(), session.calls.len()), ("The disk is full", count + 3));

    choose(&mut session);
    session.press("s");
    session.answer(Err(Problem::NoServer));
    session.answer(Ok(Answer::Done));
    assert_eq!(last(&session), GitStep::Switch(switch("topic")));
    // A later save does not switch again.
    let count = session.calls.len();
    session.press("C-x b a RET");
    session.write("more");
    session.press("C-x C-s");
    session.answer(Err(Problem::NoServer));
    session.answer(Ok(Answer::Done));
    assert!(!session.calls[count..].iter().any(|own| matches!(own.call, Call::Git { .. })));
}

#[test]
fn the_question_about_trust_replaces_the_message_about_the_save() {
    let mut session = status();
    session.press("C-x b a RET");
    session.write("new ");
    session.press("C-x g");
    refresh(&mut session);
    ask(&mut session, "b b", branches());
    session.press("RET s");
    session.answer(Err(Problem::NoServer));
    session.answer(Ok(Answer::Done));
    assert_eq!(session.editor.message(), "Saved /work/a.txt");
    let project = Project { folder: "/work".into(), has_subfolders: true };
    answer(&mut session, Err(Problem::NotTrusted { project, program: "Git".into() }));
    let screen = session.editor.screen(40, 80);
    assert!(screen.has_question, "{}", screen.bottom);
    // The first answer counts, and the switch then runs.
    let count = session.calls.len();
    session.press("C-c y");
    assert!(matches!(session.calls[count].call, Call::Trust { .. }));
    assert_eq!(last(&session), GitStep::Switch(switch("topic")));
}

#[test]
fn changes_that_do_not_fit_go_into_the_stash_after_a_question() {
    let mut session = status();
    ask(&mut session, "b b", branches());
    session.press("RET");
    answer(&mut session, Ok(Branched::InWay { paths: vec!["src/a.rs".into(), "b".into()] }));
    let question =
        "Your changes in src/a.rs and b cannot move to topic. Stash them and switch? (y/n) ";
    assert_eq!(label(&session), question);
    session.press("n");
    ask(&mut session, "b b", branches());
    session.press("RET");
    answer(&mut session, Ok(Branched::InWay { paths: vec!["b".into()] }));
    session.press("y");
    assert_eq!(last(&session), GitStep::Switch(Switch { stashes: true, ..switch("topic") }));
    answer(&mut session, Ok(Branched::Switched { is_stashed: true }));
    assert_eq!(
        session.editor.message(),
        "Switched to topic. Your changes are in the stash, and z p applies them"
    );
}

#[test]
fn a_new_branch_starts_at_the_current_one_or_at_another() {
    let mut session = status();
    session.press("C-x b a RET");
    session.write("unsaved ");
    session.press("C-x g");
    refresh(&mut session);
    ask(&mut session, "b c", branches());
    assert_eq!(label(&session), "Start the new branch at: ");
    assert_eq!(offers(&session)[..2], ["main", "topic"]);
    session.press("RET");
    assert_eq!(label(&session), "New branch from main: ");
    session.write("next");
    session.press("RET");
    // No file changes, so the unsaved text does not matter.
    let start = Some(Start::Branch("main".into()));
    assert_eq!(last(&session), GitStep::Switch(Switch { start, ..switch("next") }));
    answer(&mut session, SWITCHED);
    assert_eq!(session.editor.message(), "Created next and switched to it");

    ask(&mut session, "b c", branches());
    session.write("origin/t");
    session.press("RET n e w RET");
    assert!(label(&session).starts_with("a.txt has unsaved text"));
    session.press("w");
    let start = Some(Start::Remote { name: "origin/topic".into(), follows: false });
    assert_eq!(last(&session), GitStep::Switch(Switch { start, ..switch("new") }));

    ask(&mut session, "b n", branches());
    session.press("RET n e w RET");
    let step = GitStep::CreateBranch { name: "new".into(), start: Start::Branch("main".into()) };
    assert_eq!(last(&session), step);
    let reason = "There is a branch new already";
    answer(&mut session, Err(Problem::System(reason.into())));
    assert_eq!(session.editor.message(), reason);

    // Without a branch, the commit is the first choice.
    let head = Branches { current: None, commit: Some("0123456789".into()), ..branches() };
    ask(&mut session, "b c", head.clone());
    session.press("RET x RET");
    let start = Some(Start::Commit("0123456789".into()));
    assert_eq!(last(&session), GitStep::Switch(Switch { start, ..switch("x") }));
    ask(&mut session, "b b", head);
    session.press("RET w");
    answer(&mut session, SWITCHED);
    assert_eq!(session.editor.message(), "Switched to topic from 0123456");
}

#[test]
fn a_branch_gets_another_name() {
    let mut session = status();
    ask(&mut session, "b m", branches());
    assert_eq!(offers(&session), ["main", "topic", "topic/old"]);
    session.press("RET");
    let prompt = session.editor.prompt().unwrap();
    assert_eq!((prompt.label.as_str(), prompt.input.as_str()), ("Rename main to: ", "main"));
    let count = session.calls.len();
    session.press("RET");
    assert_eq!(session.calls.len(), count);
    ask(&mut session, "b m", branches());
    session.press("RET - 2 RET");
    let step = GitStep::RenameBranch { from: "main".into(), to: "main-2".into() };
    assert_eq!(last(&session), step);
    answer(&mut session, Ok(Branched::Done));
    assert_eq!(session.editor.message(), "Renamed main to main-2");
}

#[test]
fn a_deleted_branch_comes_back_with_an_undo() {
    let mut session = status();
    ask(&mut session, "b k", branches());
    assert_eq!(offers(&session), ["topic", "topic/old"]);
    session.press("RET");
    let delete = |is_sure| {
        let (name, commit) = ("topic".into(), "t1".into());
        GitStep::DeleteBranch { name, commit, is_sure }
    };
    assert_eq!(last(&session), delete(false));
    answer(&mut session, Ok(Branched::OnlyHere { commits: 2 }));
    let question = "topic has 2 commits that no other branch has. Delete it? (y/n) ";
    assert_eq!(label(&session), question);
    session.press("y");
    assert_eq!(last(&session), delete(true));
    let deleted = DeletedBranch { name: "topic".into(), commit: "t1".into(), settings: Vec::new() };
    answer(&mut session, Ok(Branched::Deleted(deleted.clone())));
    assert_eq!(session.editor.message(), "Deleted topic. C-/ brings it back");
    refresh(&mut session);
    session.press("C-/");
    assert_eq!(last(&session), GitStep::RestoreBranch(deleted.clone()));
    answer(&mut session, Ok(Branched::Done));
    assert_eq!(session.editor.message(), "Brought back topic");
    session.press("C-/");
    assert_eq!(last(&session), GitStep::LastDiscard);

    // After another step, the undo is no longer about the branch.
    ask(&mut session, "b k", branches());
    session.press("RET");
    answer(&mut session, Ok(Branched::Deleted(deleted)));
    ask(&mut session, "b b", branches());
    session.press("RET");
    answer(&mut session, SWITCHED);
    session.press("C-/");
    assert_eq!(last(&session), GitStep::LastDiscard);
}

#[test]
fn a_reason_stands_for_an_empty_list() {
    let mut session = status();
    let only = Branches { list: vec![branch("main", "m1")], ..branches() };
    let none = Branches { commit: None, list: Vec::new(), ..branches() };
    for (keys, own, reason) in [
        ("b b", &only, "There is no other branch. b c creates one"),
        ("b k", &only, "There is no other branch. b c creates one"),
        ("b b", &none, "main does not have a commit yet"),
        ("b c", &none, "main does not have a commit yet"),
        ("b m", &none, "main does not have a commit yet"),
    ] {
        ask(&mut session, keys, own.clone());
        assert_eq!((session.editor.message(), session.editor.prompt()), (reason, None), "{keys}");
    }
}

#[test]
fn a_step_with_a_branch_waits_for_the_trust() {
    let mut session = status();
    ask(&mut session, "b b", branches());
    session.press("RET");
    let project = Project { folder: "/work".into(), has_subfolders: true };
    answer(&mut session, Err(Problem::NotTrusted { project, program: "Git".into() }));
    refresh(&mut session);
    assert!(session.editor.screen(40, 80).has_question);
    session.press("C-c y");
    assert_eq!(last(&session), GitStep::Switch(switch("topic")));
}

#[test]
fn a_step_that_waited_for_the_trust_asks_about_later_text() {
    let mut session = status();
    ask(&mut session, "b b", branches());
    session.press("RET");
    let project = Project { folder: "/work".into(), has_subfolders: true };
    answer(&mut session, Err(Problem::NotTrusted { project, program: "Git".into() }));
    refresh(&mut session);
    session.press("C-x b a RET");
    session.write("new ");
    assert!(session.editor.screen(40, 80).has_question);
    let count = session.calls.len();
    session.press("C-c y");
    let is_step = |call: &Call| matches!(call, Call::Git { step: GitStep::Switch(_), .. });
    assert!(!session.calls[count..].iter().any(|own| is_step(&own.call)));
    assert!(session.editor.prompt().unwrap().label.starts_with("a.txt has unsaved text. Switch"));
    session.press("w");
    assert_eq!(last(&session), GitStep::Switch(switch("topic")));
}
