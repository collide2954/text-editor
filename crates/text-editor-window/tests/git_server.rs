//! Push, fetch and pull in the `*git*` buffer, against a list of calls in place of a host.
#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod session;

use std::time::Duration;

use session::{Session, line};
use text_editor_protocol::{
    Answer, Call, Combination, Combine, Combined, FileId, GitStep, LastCommit, Problem, Project,
    Push, RemoteBranch, Remotes, Repository, Target,
};

/// An editor with `*git*` for the branch `topic`.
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
    let repository = Repository {
        folder: "/work".into(),
        branch: Some("topic".into()),
        last: Some(LastCommit { id: "a1b2c3d".into(), title: "Add a list".into() }),
        ..Repository::default()
    };
    session.reply(call, Ok(Answer::Repository(Box::new(repository))));
}

fn branch(name: &str) -> RemoteBranch {
    let (remote, branch) = name.split_once('/').unwrap();
    RemoteBranch { remote: remote.into(), branch: branch.into() }
}

fn target(name: &str, distance: Option<(u64, u64)>) -> Target {
    let commit = distance.map(|_| format!("last of {name}"));
    Target { name: branch(name), commit, distance }
}

/// A branch `topic` that follows `origin/topic`.
fn remotes(distance: (u64, u64)) -> Remotes {
    Remotes {
        branch: Some("topic".into()),
        commit: Some("own".into()),
        names: vec!["origin".into()],
        upstream: Some(target("origin/topic", Some(distance))),
        push: None,
        branches: vec![branch("origin/main"), branch("origin/topic")],
    }
}

fn steps(session: &Session) -> Vec<GitStep> {
    let step = |call: &Call| match call {
        Call::Git { folder, step } => {
            assert_eq!(folder, "/work");
            Some(step.clone())
        }
        _ => None,
    };
    session.calls.iter().filter_map(|request| step(&request.call)).collect()
}

fn last(session: &Session) -> GitStep {
    steps(session).pop().unwrap()
}

/// Gives the last step its answer.
fn answer(session: &mut Session, result: Result<Answer, Problem>) {
    let call = session.last(|call| matches!(call, Call::Git { .. }));
    session.reply(call, result);
}

/// Presses a key that asks for the branches first, and gives the answer.
fn ask(session: &mut Session, key: &str, remotes: &Remotes) {
    session.press(key);
    assert_eq!(last(session), GitStep::Remotes);
    answer(session, Ok(Answer::Remotes(Box::new(remotes.clone()))));
}

fn label(session: &Session) -> &str {
    &session.editor.prompt().unwrap().label
}

fn push(to: &str) -> Push {
    Push {
        branch: "topic".into(),
        commit: "own".into(),
        to: branch(to),
        sets_upstream: false,
        replaces: None,
    }
}

fn pushed(output: &str) -> Answer {
    Answer::Pushed { is_same: false, output: output.into() }
}

fn failed(reason: &str, output: &str, is_clear: bool) -> Result<Answer, Problem> {
    Err(Problem::GitFailed { reason: reason.into(), output: output.into(), is_clear })
}

/// The lines of the pane below the file.
fn below(session: &mut Session) -> Vec<String> {
    let pane = session.editor.screen(40, 80).documentation;
    pane.map_or_default(|pane| {
        let own = pane.rows.iter().map(line).zip(&pane.details);
        own.map(|(name, detail)| format!("{name}  {detail}").trim_end().to_owned()).collect()
    })
}

#[test]
fn one_letter_pushes_to_the_upstream() {
    let mut session = status();
    ask(&mut session, "P", &remotes((2, 0)));
    assert_eq!(label(&session), "Push topic to origin/topic (u) or another branch (e)? ");
    session.press("u");
    assert_eq!(last(&session), GitStep::Push(push("origin/topic")));
    assert_eq!(session.editor.message(), "Pushing to origin/topic. C-c C-k stops it");
    assert_eq!(session.editor.screen(40, 80).mode.notes, ["pushing to origin/topic"]);
    answer(&mut session, Ok(pushed("To /server\n")));
    assert_eq!(session.editor.message(), "Pushed topic to origin/topic");
    assert!(matches!(session.calls.last().unwrap().call, Call::Repository { .. }));
    refresh(&mut session);
    assert_eq!(session.editor.screen(40, 80).mode.notes, [""; 0]);
    ask(&mut session, "P", &remotes((0, 0)));
    session.press("u");
    answer(&mut session, Ok(Answer::Pushed { is_same: true, output: String::new() }));
    assert_eq!(session.editor.message(), "origin/topic has all commits already");
}

#[test]
fn a_letter_before_the_answer_of_the_host_counts() {
    let mut session = status();
    session.press("P u");
    assert_eq!((label(&session), steps(&session).len()), ("Push ", 1));
    answer(&mut session, Ok(Answer::Remotes(Box::new(remotes((2, 0))))));
    assert_eq!(last(&session), GitStep::Push(push("origin/topic")));
    assert!(session.editor.prompt().is_none());
    answer(&mut session, Ok(pushed("")));
    // The keys of a prompt after the options count too.
    session.press("P e C-a C-k o r i g i n / x RET");
    answer(&mut session, Ok(Answer::Remotes(Box::new(remotes((2, 0))))));
    assert_eq!(last(&session), GitStep::Push(push("origin/x")));
    answer(&mut session, Ok(pushed("")));
    // After a cancel, the late answer opens nothing.
    session.press("P C-g");
    answer(&mut session, Ok(Answer::Remotes(Box::new(remotes((2, 0))))));
    assert!(session.editor.prompt().is_none());
}

#[test]
fn tab_lists_the_options_with_their_help() {
    let mut session = status();
    let push = Some(target("fork/topic", None));
    let own =
        Remotes { push, upstream: Some(target("origin/main", Some((2, 1)))), ..remotes((0, 0)) };
    ask(&mut session, "P", &own);
    let question = "Push topic to fork/topic (p), origin/main (u) or another branch (e)? ";
    assert_eq!(label(&session), question);
    assert_eq!(below(&mut session), Vec::<String>::new());
    session.press("TAB");
    let rows = [
        "p  fork/topic      Creates this branch.",
        "u  origin/main     Has 1 other commit that a pull has to get first.",
        "e  another branch  Opens a prompt for the remote and the branch.",
        "f  with force      origin/main never gets a push with force.",
    ];
    assert_eq!(below(&mut session), rows);
    session.press("down");
    let pane = session.editor.screen(40, 80).documentation.unwrap();
    assert_eq!((pane.chosen, pane.height), (Some(1), 4));
    // Another key does nothing, and the letters still work.
    session.press("x");
    assert_eq!(label(&session), question);
    session.press("RET");
    assert_eq!(last(&session), GitStep::Push(self::push("origin/main")));
    assert_eq!(below(&mut session), Vec::<String>::new());
    answer(&mut session, Ok(pushed("")));
    ask(&mut session, "P", &remotes((1, 2)));
    session.press("TAB");
    let help = "f  with force      Replaces the commits on the server, after a question.";
    assert_eq!(below(&mut session)[2], help);
}

#[test]
fn a_branch_without_an_upstream_asks_where_to() {
    let mut session = status();
    let new = Some(target("origin/topic", None));
    let own = Remotes { upstream: None, push: new, ..remotes((0, 0)) };
    let own = Remotes { branches: vec![branch("origin/main"), branch("origin/topic-2")], ..own };
    ask(&mut session, "P", &own);
    let prompt = session.editor.prompt().unwrap();
    assert_eq!((prompt.label.as_str(), prompt.input.as_str()), ("Push topic to: ", "origin/topic"));
    // `RET` takes the input, although it is the start of another name.
    assert!(session.editor.screen(40, 80).hint.is_none());
    session.press("RET");
    let new = Push { sets_upstream: true, ..push("origin/topic") };
    assert_eq!(last(&session), GitStep::Push(new));
    answer(&mut session, Ok(pushed("")));
    ask(&mut session, "P", &own);
    session.press("TAB");
    assert_eq!(session.editor.prompt().unwrap().input, "origin/topic-2");
    session.press("C-a C-k m a i n RET");
    let reason = "Write the remote and the branch, such as origin/main";
    assert_eq!(session.editor.message(), reason);
    ask(&mut session, "P", &own);
    session.press("C-a C-k C-n RET");
    let new = Push { sets_upstream: true, ..push("origin/main") };
    assert_eq!(last(&session), GitStep::Push(new));
    answer(&mut session, Ok(pushed("")));
    // The branch with the same name exists already.
    let own = Remotes { push: Some(target("origin/topic", Some((1, 1)))), ..own };
    ask(&mut session, "P", &own);
    let question = "Push topic to origin/topic (p), another branch (e) or with force (f)? ";
    assert_eq!(label(&session), question);
}

#[test]
fn a_push_with_force_names_the_branch_and_the_lost_commits() {
    let mut session = status();
    ask(&mut session, "P", &remotes((1, 2)));
    session.press("f");
    let question = "Push topic to origin/topic with force? This removes 2 commits there (y/n) ";
    assert_eq!(label(&session), question);
    session.press("n");
    assert_eq!(steps(&session).len(), 1);
    ask(&mut session, "P", &remotes((1, 2)));
    session.press("f y");
    let forced = Push { replaces: Some("last of origin/topic".into()), ..push("origin/topic") };
    assert_eq!(last(&session), GitStep::Push(forced.clone()));
    answer(&mut session, Ok(pushed("")));

    ask(&mut session, "P", &remotes((1, 0)));
    session.press("f");
    let reason = "No commit is in the way, so a push without force is enough";
    assert_eq!(session.editor.message(), reason);
    for name in ["origin/main", "origin/master"] {
        let upstream = Some(target(name, Some((1, 2))));
        ask(&mut session, "P", &Remotes { upstream, ..remotes((0, 0)) });
        session.press("f");
        assert_eq!(session.editor.message(), format!("{name} never gets a push with force"));
        assert!(session.editor.prompt().is_none());
    }
    // With a main branch as the upstream, only the other one is left.
    let own = Remotes {
        upstream: Some(target("origin/main", Some((1, 2)))),
        push: Some(target("origin/topic", Some((1, 2)))),
        ..remotes((0, 0))
    };
    ask(&mut session, "P", &own);
    session.press("f y");
    assert_eq!(last(&session), GitStep::Push(forced.clone()));
    answer(&mut session, Ok(pushed("")));
    let own = Remotes { upstream: Some(target("fork/topic", Some((1, 1)))), ..own };
    ask(&mut session, "P", &own);
    session.press("f");
    assert_eq!(label(&session), "Push with force to origin/topic (p) or fork/topic (u)? ");
    session.press("p");
    assert_eq!(label(&session), question);
    session.press("y");
    assert_eq!(last(&session), GitStep::Push(forced));
}

#[test]
fn a_fetch_asks_for_the_remote() {
    let mut session = status();
    ask(&mut session, "f", &remotes((0, 0)));
    assert_eq!(label(&session), "Fetch from origin (u) or all remotes (a)? ");
    session.press("a");
    assert_eq!(last(&session), GitStep::Fetch { remote: None });
    assert_eq!(session.editor.message(), "Fetching from all remotes. C-c C-k stops it");
    let fetched = |changed: &[&str]| {
        let changed = changed.iter().map(|name| (*name).to_owned()).collect();
        Ok(Answer::Fetched { changed, commit: None, output: String::new() })
    };
    answer(&mut session, fetched(&["origin/main", "origin/topic"]));
    let message = "Fetched the new commits of origin/main and origin/topic";
    assert_eq!(session.editor.message(), message);
    let names = vec!["fork".into(), "origin".into()];
    let own = Remotes { names, ..remotes((0, 0)) };
    ask(&mut session, "f", &own);
    let question = "Fetch from origin (u), all remotes (a) or another one (e)? ";
    assert_eq!(label(&session), question);
    session.press("e f o RET");
    assert_eq!(last(&session), GitStep::Fetch { remote: Some("fork".into()) });
    answer(&mut session, fetched(&[]));
    assert_eq!(session.editor.message(), "Fetched, and nothing is new");
}

fn combination(how: Option<Combine>) -> Combination {
    Combination {
        branch: "topic".into(),
        commit: Some("own".into()),
        from: "origin/topic".into(),
        other: "theirs".into(),
        how,
    }
}

/// Pulls from the upstream, up to the call that combines the branches.
fn pull(session: &mut Session) {
    ask(session, "F", &remotes((1, 0)));
    assert_eq!(label(session), "Pull from origin/topic (u) or another branch (e)? ");
    session.press("u");
    assert_eq!(last(session), GitStep::FetchBranch(branch("origin/topic")));
    assert_eq!(session.editor.message(), "Pulling from origin/topic. C-c C-k stops it");
    let (commit, output) = (Some("theirs".into()), String::new());
    answer(session, Ok(Answer::Fetched { changed: Vec::new(), commit, output }));
    assert_eq!(last(session), GitStep::Combine(combination(None)));
}

#[test]
fn a_pull_gets_the_commits_and_adds_them() {
    let mut session = status();
    for (combined, message) in [
        (Combined::Nothing, "topic has all commits of origin/topic already"),
        (Combined::Forward { commits: 1 }, "Pulled 1 commit from origin/topic"),
        (Combined::Merged { commits: 2 }, "Merged 2 commits from origin/topic"),
        (
            Combined::Rebased { own: 1, left_out: 0, commits: 2 },
            "Pulled 2 commits from origin/topic, and moved your 1 commit after them",
        ),
        (
            Combined::Rebased { own: 0, left_out: 1, commits: 2 },
            "Pulled 2 commits from origin/topic, and left out your 1 commit, whose changes the \
             server already has",
        ),
        (
            Combined::Rebased { own: 2, left_out: 1, commits: 1 },
            "Pulled 1 commit from origin/topic, moved your 2 commits after them and left out 1, \
             whose changes the server already has",
        ),
        (
            Combined::Conflicts { how: Combine::Merge, paths: vec!["a.rs".into(), "b".into()] },
            "The merge has conflicts in a.rs and b. Solve and stage them, then press m m",
        ),
        (
            Combined::Conflicts { how: Combine::Rebase, paths: vec!["a.rs".into()] },
            "The rebase has conflicts in a.rs. Solve and stage them, then press r r",
        ),
    ] {
        pull(&mut session);
        answer(&mut session, Ok(Answer::Combined(combined)));
        assert_eq!(session.editor.message(), message);
        assert!(matches!(session.calls.last().unwrap().call, Call::Repository { .. }));
    }
}

#[test]
fn a_pull_asks_if_both_sides_have_commits() {
    let mut session = status();
    for (key, how) in [("m", Combine::Merge), ("r", Combine::Rebase)] {
        pull(&mut session);
        let undecided = Combined::Undecided { own: 1, commits: 2 };
        answer(&mut session, Ok(Answer::Combined(undecided)));
        let question = "topic has 1 own commit and origin/topic has 2 others. \
                        Combine them with a merge (m) or a rebase (r)? ";
        assert_eq!(label(&session), question);
        session.press(key);
        assert_eq!(last(&session), GitStep::Combine(combination(Some(how))));
        answer(&mut session, Ok(Answer::Combined(Combined::Merged { commits: 2 })));
    }
    // The question waits for another prompt of the user.
    pull(&mut session);
    session.press("M-x");
    answer(&mut session, Ok(Answer::Combined(Combined::Undecided { own: 1, commits: 2 })));
    assert_eq!(label(&session), "M-x ");
    session.press("C-g");
    assert!(label(&session).starts_with("topic has 1 own commit"));
}

#[test]
fn a_repository_without_a_remote_or_a_branch_has_a_clear_message() {
    let mut session = status();
    let none = Remotes { names: Vec::new(), upstream: None, ..remotes((0, 0)) };
    for key in ["P", "f", "F"] {
        ask(&mut session, key, &none);
        let message = "This repository is without a remote. \"git remote add\" adds one";
        assert_eq!(session.editor.message(), message);
        assert!(session.editor.prompt().is_none());
    }
    let detached = Remotes { branch: None, upstream: None, ..remotes((0, 0)) };
    for key in ["P", "F"] {
        ask(&mut session, key, &detached);
        let message = "No branch is checked out, so there is none to push or to pull into";
        assert_eq!(session.editor.message(), message);
    }
    ask(&mut session, "P", &Remotes { commit: None, ..remotes((0, 0)) });
    assert_eq!(session.editor.message(), "topic does not have a commit yet");
}

#[test]
fn a_step_with_a_server_can_stop_and_only_one_runs() {
    let mut session = status();
    session.press("C-c C-k");
    assert_eq!(session.editor.message(), "Git is not talking to a server");
    ask(&mut session, "P", &remotes((1, 0)));
    session.press("u");
    let running = session.calls.last().unwrap().id;
    let count = session.calls.len();
    session.press("f");
    let message = "Git is still pushing to origin/topic. C-c C-k in *git* stops it";
    assert_eq!((session.editor.message(), session.calls.len()), (message, count));
    // The window stays usable.
    session.press("C-x b a RET");
    session.write("text");
    assert_eq!(session.text(), "textone\n");
    session.press("C-x C-s");
    session.answer(Err(Problem::NoServer));
    let save = session.last(|call| matches!(call, Call::Save { .. }));
    session.reply(save, Ok(Answer::Done));
    session.press("C-x C-c");
    assert_eq!(label(&session), "Git is still pushing to origin/topic. Quit anyway? (y/n) ");
    session.press("n C-x g");
    refresh(&mut session);
    session.press("C-c C-k");
    assert_eq!(session.calls.last().unwrap().call, Call::StopGit { call: running });
    session.reply(running, Err(Problem::Stopped));
    let message = "Stopped. A fetch shows if the commits have arrived";
    assert_eq!(session.editor.message(), message);
    ask(&mut session, "f", &remotes((1, 0)));
    session.press("u");
    let running = session.calls.last().unwrap().id;
    session.press("C-c C-k");
    session.reply(running, Err(Problem::Stopped));
    assert_eq!(session.editor.message(), "Stopped");
}

#[test]
fn the_output_of_a_failure_opens_only_if_it_says_more() {
    let mut session = status();
    let push = |session: &mut Session, result| {
        ask(session, "P", &remotes((1, 0)));
        session.press("u");
        answer(session, result);
        refresh(session);
    };
    session.press("$");
    assert_eq!(session.editor.message(), "Git has written nothing");
    let reason = "origin/topic has commits that are not in topic. Pull them first";
    push(&mut session, failed(reason, "To /server\nerror: failed\n", true));
    assert_eq!(session.editor.message(), reason);
    assert_eq!(below(&mut session), Vec::<String>::new());
    let output = "The tests fail:\n  one\nerror: failed to push some refs\n";
    let reason = "Not pushed. A hook or Git stopped it: The tests fail";
    push(&mut session, failed(reason, output, false));
    assert_eq!(session.editor.message(), reason);
    let pane = session.editor.screen(40, 80).documentation.unwrap();
    assert_eq!((pane.mode.name.as_str(), pane.mode.is_active), ("*git output*", false));
    assert_eq!(pane.lines()[..2], ["The tests fail:", "  one"]);
    // The next step closes the old output.
    ask(&mut session, "P", &remotes((1, 0)));
    assert!(session.editor.screen(40, 80).documentation.is_some());
    session.press("u");
    assert!(session.editor.screen(40, 80).documentation.is_none());
    assert_eq!(session.editor.message(), "Pushing to origin/topic. C-c C-k stops it");
    answer(&mut session, Ok(pushed("")));
    refresh(&mut session);
    // The answer of a server often has the address for a review.
    let output = "remote: \nremote: Open https://example.com/new\nTo /server\n";
    push(&mut session, Ok(pushed(output)));
    let message = "Pushed topic to origin/topic. $ shows the answer of the server";
    assert_eq!(session.editor.message(), message);
    session.press("$");
    let pane = session.editor.screen(40, 80).documentation.unwrap();
    assert!(pane.mode.is_active);
    assert_eq!(pane.lines()[1], "remote: Open https://example.com/new");
}

#[test]
fn a_step_with_a_server_waits_for_the_trust() {
    let mut session = status();
    ask(&mut session, "P", &remotes((1, 0)));
    session.press("u");
    let project = Project { folder: "/work".into(), has_subfolders: true };
    answer(&mut session, Err(Problem::NotTrusted { project, program: "Git".into() }));
    refresh(&mut session);
    let screen = session.editor.screen(40, 80);
    assert!(screen.has_question, "{}", screen.bottom);
    assert_eq!(screen.mode.notes, [""; 0]);
    session.press("C-c y");
    assert_eq!(last(&session), GitStep::Push(push("origin/topic")));
    assert_eq!(steps(&session).len(), 3);
}

/// Without a host, no answer ends the step any more.
#[test]
fn a_lost_host_ends_the_step() {
    let mut session = status();
    ask(&mut session, "f", &remotes((1, 0)));
    session.press("u");
    session.editor.disconnect("The host has ended", Duration::ZERO);
    assert_eq!(session.editor.screen(40, 80).mode.notes, [""; 0]);
    session.press("C-c C-k");
    assert_eq!(session.editor.message(), "Git is not talking to a server");
}
