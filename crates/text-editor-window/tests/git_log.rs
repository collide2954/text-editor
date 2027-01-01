//! The commits in `*git log*` and `*git*`, against a list of calls in place of a host.
#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod session;

use session::{Session, line};
use text_editor_protocol::{
    Answer, Area, Branch, Branches, Call, ChangeState, ChangedFile, Commit, Committer, Diff,
    FileId, GitStep, Hunk, HunkLine, HunkLineKind, LastCommit, Log, Problem, Repository, Start,
    Switch, Upstream, WholeCommit,
};

/// January 2, 2024, 10:04:05 UTC. This is the same day in almost every time zone.
const TIME: i64 = 1_704_189_845;

fn commit(id: char, title: &str, names: &[&str]) -> Commit {
    let id = id.to_string();
    Commit {
        id: id.repeat(40),
        short: id.repeat(7),
        title: title.into(),
        author: "Zoë Ä".into(),
        time: TIME,
        names: names.iter().map(|name| (*name).into()).collect(),
    }
}

fn commits() -> Vec<Commit> {
    vec![
        commit('c', "Count\tthe words", &["main", "v1"]),
        commit('b', "Add a parser", &["origin/main"]),
        commit('a', "Start", &[]),
    ]
}

fn log(commits: Vec<Commit>, has_more: bool) -> Log {
    Log { folder: "/work".into(), branch: Some("main".into()), commits, has_more }
}

fn whole(id: char) -> WholeCommit {
    let line = |kind, text: &str| HunkLine { kind, text: text.into() };
    let hunk = |start: usize| Hunk {
        head: format!("@@ -{start} +{start} @@"),
        start,
        lines: vec![line(HunkLineKind::Old, "-one"), line(HunkLineKind::New, "+1")],
    };
    let file = |path: &str, hunks| ChangedFile {
        area: Area::Staged,
        path: path.into(),
        state: ChangeState::Modified,
        id: 0,
        diff: Some(Diff { hunks, ..Diff::default() }),
    };
    WholeCommit {
        commit: commit(id, "Add a parser", &["main", "v1"]),
        mail: "zoe@example.com".into(),
        committer: None,
        parents: vec!["aaaaaaa".into()],
        message: "Add a parser\n\nIt reads words.".into(),
        files: vec![file("a.rs", vec![hunk(1), hunk(9)]), file("b.rs", vec![hunk(1)])],
    }
}

fn repository(ahead: Vec<Commit>, behind: Vec<Commit>, distance: (u64, u64)) -> Repository {
    Repository {
        folder: "/work".into(),
        branch: Some("main".into()),
        last: Some(LastCommit { id: "ccccccc".into(), title: "Count the words".into() }),
        upstream: Some(Upstream { name: "origin/main".into(), distance: Some(distance) }),
        unpushed: ahead,
        unpulled: behind,
        ..Repository::default()
    }
}

fn tell(session: &mut Session, repository: Repository) {
    let call = session.last(|call| matches!(call, Call::Repository { .. }));
    session.reply(call, Ok(Answer::Repository(Box::new(repository))));
}

/// An editor with a file and with `*git*`.
fn status() -> Session {
    let mut session = Session::new();
    session.open(FileId(0), "/work/a.txt", "one\n");
    session.press("C-x g");
    let commits = commits();
    tell(&mut session, repository(commits[..1].to_vec(), commits[1..].to_vec(), (1, 5)));
    session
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

/// Gives the last call its answer.
fn answer(session: &mut Session, answer: Answer) {
    let call = session.calls.last().unwrap().id;
    session.reply(call, Ok(answer));
}

/// An editor that shows the log.
fn opened() -> Session {
    let mut session = status();
    session.press("l l");
    assert_eq!(last(&session), GitStep::Log { count: 256 });
    answer(&mut session, Answer::Log(Box::new(log(commits(), true))));
    assert_eq!(session.editor.name(), "*git log*");
    session
}

fn show(id: char) -> GitStep {
    GitStep::Show { id: id.to_string().repeat(40) }
}

fn lines(session: &mut Session, width: usize) -> Vec<String> {
    let effects = session.editor.set_size(40, width);
    session.take(effects);
    let rows = session.editor.screen(40, width).rows;
    rows.iter().map(|row| line(row).trim_end().to_owned()).collect()
}

/// The text of the line with the cursor.
fn here(session: &mut Session) -> String {
    let rows = session.editor.screen(40, 80).rows;
    line(rows.iter().find(|row| row.is_current).unwrap()).trim_end().to_owned()
}

/// The lines of the pane below the buffer.
fn below(session: &mut Session) -> Vec<String> {
    session.editor.screen(80, 80).documentation.map_or_default(|pane| pane.lines())
}

/// The line with the cursor in the pane.
fn below_here(session: &mut Session) -> String {
    let pane = session.editor.screen(40, 80).documentation.unwrap();
    pane.rows.iter().find(|row| row.is_current).unwrap().text()
}

#[test]
fn the_log_lists_the_commits_with_their_authors_and_dates() {
    let mut session = opened();
    let expected = [
        "Commits of main",
        "ccccccc  main v1 Count the words                     Zoë Ä  Jan  2  2024",
        "bbbbbbb  origin/main Add a parser                    Zoë Ä  Jan  2  2024",
        "aaaaaaa  Start                                       Zoë Ä  Jan  2  2024",
        "+ shows more commits",
    ];
    assert_eq!(lines(&mut session, 72), expected);
    // The titles keep their room in a small window.
    let ends = |session: &mut Session, width| lines(session, width)[3].clone();
    assert_eq!(ends(&mut session, 70), format!("{:58}Jan  2  2024", "aaaaaaa  Start"));
    assert_eq!(ends(&mut session, 60), "aaaaaaa  Start");
    assert_eq!(here(&mut session).split(' ').next(), Some("ccccccc"));
    assert_eq!(session.editor.screen(40, 80).mode.branch.as_deref(), Some("main"));
}

#[test]
fn the_number_of_an_issue_in_a_title_is_no_color() {
    let mut session = status();
    session.press("l l");
    answer(&mut session, Answer::Log(Box::new(log(vec![commit('a', "Fix #123456", &[])], false))));
    let rows = session.editor.screen(20, 72).rows;
    assert!(line(&rows[1]).contains("Fix #123456"));
    assert!(rows.iter().all(|row| row.swatches.is_empty()));
}

/// The mark is at the end of the title, before the author and the date.
#[test]
fn a_title_that_is_cut_off_has_a_mark() {
    let mut session = status();
    session.press("l l");
    let mut own = commits();
    own[2].title = "Start with everything that the first version needs".into();
    answer(&mut session, Answer::Log(Box::new(log(own, false))));
    let row = "aaaaaaa  Start with everything that the first versi\u{203a} Zoë Ä  Jan  2  2024";
    assert_eq!(lines(&mut session, 72)[3], row);
    let cut = |session: &mut Session, width: usize| {
        session.editor.set_size(40, width);
        session.editor.screen(40, width).rows[3].fringe.is_cut
    };
    assert_eq!(cut(&mut session, 72), [false; 2]);
    // Without the columns, the mark is at the edge of the window.
    assert_eq!(cut(&mut session, 40), [false, true]);
    assert_eq!(cut(&mut session, 200), [false; 2]);
}

#[test]
fn n_and_p_go_to_the_next_commit() {
    let mut session = opened();
    let mut go = |keys: &str| {
        session.press(keys);
        (here(&mut session)[..7].to_owned(), session.editor.message().to_owned())
    };
    assert_eq!(go("n"), ("bbbbbbb".into(), String::new()));
    assert_eq!(go("n"), ("aaaaaaa".into(), String::new()));
    assert_eq!(go("n"), ("aaaaaaa".into(), "No more commits".into()));
    assert_eq!(go("p p"), ("ccccccc".into(), String::new()));
    assert_eq!(go("p"), ("ccccccc".into(), "No commits above".into()));
    // Without the pane, a movement reads no commit.
    assert_eq!(last(&session), GitStep::Log { count: 256 });
    session.press("s");
    assert_eq!(session.editor.message(), "s is undefined here");
}

#[test]
fn enter_shows_a_commit_with_its_changes() {
    let mut session = opened();
    session.press("n RET");
    assert_eq!(last(&session), show('b'));
    answer(&mut session, Answer::Commit(Box::new(whole('b'))));
    let expected = [
        &format!("Commit:    {}", "b".repeat(40)),
        "Names:     main, v1",
        "Author:    Zoë Ä <zoe@example.com>",
    ];
    let lines = below(&mut session);
    assert_eq!(lines[..3], expected);
    // The time is the one of this computer.
    assert!(lines[3].starts_with("Date:      Jan "), "{}", lines[3]);
    let expected = [
        "",
        "Add a parser",
        "",
        "It reads words.",
        "",
        "Changes (2)",
        "modified   a.rs",
        "@@ -1 +1 @@",
        "-one",
        "+1",
        "@@ -9 +9 @@",
        "-one",
        "+1",
        "modified   b.rs",
        "@@ -1 +1 @@",
        "-one",
        "+1",
    ];
    assert_eq!(lines[4..], expected);

    // The pane has the keyboard focus.
    session.press("n n");
    assert_eq!(below_here(&mut session), "@@ -1 +1 @@");
    session.press("C-n TAB");
    assert_eq!(below_here(&mut session), "@@ -1 +1 @@\u{2026}");
    session.press("p TAB");
    assert_eq!(below(&mut session)[10..12], ["modified   a.rs\u{2026}", "modified   b.rs"]);
    session.press("TAB");
    assert_eq!(below(&mut session)[11], "@@ -1 +1 @@\u{2026}");
    session.press("p");
    assert_eq!(session.editor.message(), "No changes above");
    session.press("C-p TAB");
    assert_eq!(session.editor.message(), "Nothing to unfold here");
    session.press("q");
    assert_eq!((below(&mut session).len(), session.editor.name()), (0, "*git log*"));
    session.press("q");
    assert_eq!(session.editor.name(), "*git*");
}

#[test]
fn an_open_pane_follows_the_cursor_in_the_list() {
    let mut session = opened();
    session.press("RET");
    answer(&mut session, Answer::Commit(Box::new(whole('c'))));
    session.press("C-x o n");
    assert_eq!(last(&session), show('b'));
    let late = session.calls.last().unwrap().id;
    session.press("n");
    assert_eq!(last(&session), show('a'));
    session.reply(late, Ok(Answer::Commit(Box::new(whole('b')))));
    assert!(below(&mut session)[0].ends_with('c'));
    answer(&mut session, Answer::Commit(Box::new(whole('a'))));
    assert!(below(&mut session)[0].ends_with('a'));
    // The keyboard focus stays in the list.
    session.press("p");
    assert_eq!(here(&mut session)[..7], *"bbbbbbb");
    // Another buffer does not get the pane of a late answer.
    session.press("C-x o q RET C-x b RET");
    assert_eq!(session.editor.name(), "*git*");
}

#[test]
fn a_commit_can_have_a_committer_and_more_parents() {
    let mut session = opened();
    session.press("RET");
    let mut own = whole('c');
    own.committer =
        Some(Committer { name: "Bot".into(), mail: "bot@example.com".into(), time: TIME });
    own.parents.push("bbbbbbb".into());
    (own.files, own.commit.names) = (Vec::new(), Vec::new());
    answer(&mut session, Answer::Commit(Box::new(own)));
    let lines = below(&mut session);
    assert_eq!(lines[1], "Merges:    aaaaaaa, bbbbbbb");
    assert!(lines[4].starts_with("Committer: Bot <bot@example.com>, Jan "), "{}", lines[4]);
    assert_eq!(lines.last().unwrap(), "No changes besides those of its parents");

    session.press("q n RET");
    let call = session.calls.last().unwrap().id;
    session.reply(call, Err(Problem::Outdated));
    let message = "This commit does not exist any more. g reads the list again";
    assert_eq!(session.editor.message(), message);
}

#[test]
fn a_longer_log_keeps_the_cursor_at_its_commit() {
    let mut session = opened();
    assert_eq!(lines(&mut session, 80).len(), 5);
    session.press("n +");
    assert_eq!(last(&session), GitStep::Log { count: 512 });
    let mut more = commits();
    more.insert(0, commit('d', "Newer", &[]));
    answer(&mut session, Answer::Log(Box::new(log(more, false))));
    assert_eq!(here(&mut session)[..7], *"bbbbbbb");
    assert_eq!(lines(&mut session, 80).len(), 5);
    session.press("+");
    assert_eq!(session.editor.message(), "There are no older commits");
    session.press("g");
    assert_eq!(last(&session), GitStep::Log { count: 512 });
}

#[test]
fn a_new_state_of_the_branch_renews_an_open_log() {
    let mut session = opened();
    session.press("q g");
    let state = |ahead| {
        let commits = commits();
        repository(commits[..1].to_vec(), commits[1..].to_vec(), (ahead, 5))
    };
    tell(&mut session, state(1));
    assert!(matches!(session.calls.last().unwrap().call, Call::Repository { .. }));
    session.press("g");
    tell(&mut session, state(2));
    assert_eq!(last(&session), GitStep::Log { count: 256 });
    answer(&mut session, Answer::Log(Box::new(log(commits()[1..].to_vec(), false))));
    // The log stays behind the other buffer.
    assert_eq!(session.editor.name(), "*git*");
    session.press("C-x b");
    session.write("*git log*");
    session.press("RET");
    assert_eq!(lines(&mut session, 80).len(), 3);
}

#[test]
fn a_branch_without_a_commit_has_no_log() {
    let mut session = status();
    session.press("+");
    assert_eq!(session.editor.message(), "+ is undefined here");
    session.press("l l");
    answer(&mut session, Answer::Log(Box::new(log(Vec::new(), false))));
    assert_eq!(session.editor.name(), "*git*");
    assert_eq!(session.editor.message(), "main does not have a commit yet");
}

#[test]
fn the_view_lists_the_commits_that_only_one_side_has() {
    let mut session = status();
    let expected = [
        "Head:     main  Count the words",
        "Upstream: origin/main  1 ahead, 5 behind",
        "",
        "No changes",
        "",
        "Not pushed to origin/main (1)",
        "ccccccc  main v1 Count the words",
        "",
        "Not pulled from origin/main (5)",
        "bbbbbbb  origin/main Add a parser",
        "aaaaaaa  Start",
        "3 more are not listed here",
    ];
    assert_eq!(lines(&mut session, 80), expected);
    session.press("n s");
    assert_eq!(session.editor.message(), "No change here");
    session.press("TAB");
    assert_eq!(session.editor.message(), "Nothing to unfold here");
    session.press("n RET");
    assert_eq!(last(&session), show('b'));
    answer(&mut session, Answer::Commit(Box::new(whole('b'))));
    assert!(below(&mut session)[0].ends_with('b'));
    session.press("C-x o n");
    assert_eq!(last(&session), show('a'));

    // The cursor stays at its commit, and a section folds.
    session.press("p g");
    let mut state = repository(commits(), Vec::new(), (3, 0));
    state.unpushed.rotate_right(1);
    tell(&mut session, state);
    assert_eq!(here(&mut session), "bbbbbbb  origin/main Add a parser");
    session.press("p p C-p TAB");
    assert_eq!(here(&mut session), "Not pushed to origin/main (3)\u{2026}");
}

/// Gives the request for the branches its answer.
fn tell_branches(session: &mut Session) {
    assert_eq!(last(session), GitStep::Branches);
    let main = Branch {
        name: "main".into(),
        server: None,
        commit: "c".repeat(40),
        title: "Count the words".into(),
        upstream: None,
    };
    let (current, commit) = (Some("main".into()), Some("c".repeat(40)));
    let own = Branches { current, commit, list: vec![main] };
    answer(session, Answer::Branches(Box::new(own)));
}

fn offers(session: &Session) -> Vec<String> {
    session.editor.offers().into_iter().map(|(name, _)| name).collect()
}

#[test]
fn a_new_branch_can_start_at_the_commit_under_the_cursor() {
    let mut session = opened();
    session.press("n b c");
    tell_branches(&mut session);
    assert_eq!(offers(&session), ["bbbbbbb", "main"]);
    session.press("RET");
    assert_eq!(session.editor.prompt().unwrap().label, "New branch from bbbbbbb: ");
    session.press("x RET");
    let start = Start::Commit("b".repeat(40));
    let switch = Switch { to: "x".into(), start: Some(start.clone()), stashes: false };
    assert_eq!(last(&session), GitStep::Switch(switch));

    // The same in `*git*`, and the branches stay in the list.
    session.press("q M-< n n b n");
    tell_branches(&mut session);
    session.press("RET y RET");
    assert_eq!(last(&session), GitStep::CreateBranch { name: "y".into(), start });
    session.press("b n");
    tell_branches(&mut session);
    session.press("m a i n RET z RET");
    let start = Start::Branch("main".into());
    assert_eq!(last(&session), GitStep::CreateBranch { name: "z".into(), start });

    // Other acts and other lines have only the branches.
    session.press("b m");
    tell_branches(&mut session);
    assert_eq!(offers(&session), ["main"]);
    session.press("C-g M-< b c");
    tell_branches(&mut session);
    assert_eq!(offers(&session), ["main"]);
}
