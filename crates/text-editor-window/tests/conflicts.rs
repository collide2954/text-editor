//! The merge conflicts in a file: their colors and names, and the question which version stays.
#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod session;

use session::{Session, line};
use text_editor_protocol::{
    Answer, Area, Call, ChangeState, ChangedFile, Event, FileId, Repository, StepKind, Stopped,
};
use text_editor_window::Version::{Lower, Upper};

const TEXT: &str = "one
<<<<<<< HEAD
mine
=======
theirs
too
>>>>>>> origin/main
two
<<<<<<< HEAD
=======
new
>>>>>>> origin/main
";

const FILE: FileId = FileId(0);

fn opened(text: &str) -> Session {
    let mut session = Session::new();
    session.open(FILE, "/work/a.txt", text);
    session.editor.hear(Event::Branch { file: FILE, branch: Some("topic".into()) });
    session.editor.screen(20, 80);
    session
}

fn rows(session: &mut Session) -> Vec<String> {
    let screen = session.editor.screen(20, 80);
    screen.rows.iter().map(|row| line(row).trim_end().to_owned()).collect()
}

fn question(session: &Session) -> &str {
    &session.editor.prompt().unwrap().label
}

fn line_of_cursor(session: &Session) -> usize {
    let document = session.editor.document();
    document.text().place(document.selections().cursor()).line
}

/// Opens `*git*` with a conflict in `a.txt`.
fn status(session: &mut Session, kind: StepKind) {
    session.press("C-x g");
    let conflict = ChangedFile {
        area: Area::Unstaged,
        path: "a.txt".into(),
        state: ChangeState::Conflict { has_marks: true },
        id: 1,
        diff: None,
    };
    let stopped = Stopped {
        kind,
        other: Some("origin/main".into()),
        branch: None,
        commit: None,
        progress: None,
    };
    let repository = Repository {
        folder: "/work".into(),
        files: vec![conflict],
        stopped: Some(stopped),
        ..Repository::default()
    };
    session.answer(Ok(Answer::Repository(Box::new(repository))));
}

#[test]
fn the_versions_have_their_colors_and_the_names_of_the_branches() {
    let mut session = opened(TEXT);
    let screen = session.editor.screen(20, 80);
    let versions: Vec<_> = screen.rows.iter().take(8).map(|row| row.version).collect();
    let [upper, lower] = [Some(Upper), Some(Lower)];
    assert_eq!(versions, [None, upper, upper, None, lower, lower, lower, None]);
    let expected =
        ["one", "        topic", "mine", "", "theirs", "too", "        origin/main", "two"];
    assert_eq!(rows(&mut session)[..8], expected);
    // The line of the cursor and a selected line are as in the file.
    session.press("down");
    assert_eq!(rows(&mut session)[1..4], ["<<<<<<< HEAD", "mine", ""]);
    session.press("S-down S-down S-down");
    assert_eq!(rows(&mut session)[1..4], ["<<<<<<< HEAD", "mine", "======="]);
    session.press("C-g C-s = =");
    assert_eq!(rows(&mut session)[3], "=======");
}

/// The lines of prose are wrapped, and so are the marks with a long name.
#[test]
fn a_mark_with_more_than_one_row_has_its_name_once() {
    let mut session = Session::new();
    let text = "one\n<<<<<<< HEAD\nmine\n=======\ntheirs are two rows\n>>>>>>> 3f2a1b4 (Title)\n";
    session.open(FILE, "/work/a.md", text);
    let mut last_rows = |keys: &str| {
        session.editor.screen(20, 16);
        session.press(keys);
        let rows = session.editor.screen(20, 16).rows;
        assert!(rows[4..8].iter().all(|row| row.version == Some(Lower)));
        rows[4..8].iter().map(|row| line(row).trim_end().to_owned()).collect::<Vec<_>>()
    };
    assert_eq!(last_rows("C-a"), ["theirs are two", "rows", "        3f2a1b4", ""]);
    // With the cursor in the second row, both are as in the file.
    assert_eq!(last_rows("M-> up"), ["theirs are two", "rows", ">>>>>>> 3f2a1b4", "(Title)"]);
}

#[test]
fn a_question_goes_through_all_conflicts() {
    let mut session = opened(TEXT);
    session.press("C-c m");
    let first =
        "Conflict 1 of 2. Take topic (u), origin/main (l) or both (b)? n goes to the next one. ";
    assert_eq!((question(&session), line_of_cursor(&session)), (first, 2));
    session.press("n");
    let second = first.replace("1 of", "2 of");
    assert_eq!((question(&session), line_of_cursor(&session)), (second.as_str(), 9));
    session.press("n p p");
    assert_eq!(question(&session), first);
    session.press("l");
    let last = "Conflict 1 of 1. Take topic (u), origin/main (l) or both (b)? ";
    assert_eq!((question(&session), line_of_cursor(&session)), (last, 5));
    assert!(session.text().starts_with("one\ntheirs\ntoo\ntwo\n<<<<<<< HEAD\n"));
    session.press("u");
    assert_eq!(session.text(), "one\ntheirs\ntoo\ntwo\n");
    assert_eq!(session.editor.prompt(), None);
    assert_eq!(session.editor.message(), "No more conflicts in a.txt. Save and stage it");
    // Each answer is an undo step, and its conflict is there again.
    session.press("C-/");
    assert_eq!(
        rows(&mut session)[4..8],
        ["        topic", "=======", "new", "        origin/main"]
    );
    session.press("C-/");
    assert_eq!(session.text(), TEXT);
    session.press("C-g C-c m b");
    assert!(session.text().starts_with("one\nmine\ntheirs\ntoo\ntwo\n"));
}

#[test]
fn the_question_starts_at_the_cursor_and_lists_its_answers() {
    let mut session = opened(TEXT);
    session.press("C-c m n C-g");
    assert_eq!((session.editor.prompt(), line_of_cursor(&session)), (None, 9));
    session.press("C-c m");
    assert!(question(&session).starts_with("Conflict 2 of 2"));
    session.press("TAB");
    let pane = session.editor.screen(20, 80).documentation.unwrap();
    let expected = [
        "topic             Removes the lower version.",
        "origin/main       Removes the upper version.",
        "both              Removes only the marks of Git.",
        "the next one      Skips this conflict.",
        "the previous one  Returns to the conflict above.",
    ];
    assert_eq!(pane.details, expected);
    // After the last conflict, the question starts at the first one again.
    session.press("C-g down down down C-c m");
    assert!(question(&session).starts_with("Conflict 1 of 2"));
}

#[test]
fn a_file_without_conflicts_says_so() {
    let mut session = opened("one\n=======\n");
    session.press("C-c m");
    assert_eq!((session.editor.message(), session.editor.prompt()), ("No conflicts here", None));
}

#[test]
fn git_opens_a_file_at_its_first_conflict() {
    let mut session = Session::with("text");
    status(&mut session, StepKind::Rebase);
    session.press("n");
    let screen = session.editor.screen(20, 80);
    let current = screen.rows.iter().find(|row| row.is_current).unwrap();
    assert!(line(current).contains("a.txt"), "{current:?}");
    session.press("RET");
    assert_eq!(session.calls.last().unwrap().call, Call::Open { path: "/work/a.txt".into() });
    let (file, path) = (FileId(1), "/work/a.txt".to_owned());
    let text = TEXT.replace(">>>>>>> origin/main", ">>>>>>> 22cd301 (Count (all) words)");
    session.answer(Ok(Answer::Opened { file, path, text }));
    session.editor.hear(Event::Branch { file, branch: Some("26f35a1".into()) });
    assert_eq!(line_of_cursor(&session), 2);
    assert_eq!(session.editor.message(), "2 conflicts. C-c m takes one version or both");
    session.press("C-c m");
    assert!(question(&session).contains("Take origin/main (u), 22cd301 (l) or both (b)?"));
    session.press("C-g");
    // `HEAD` is the new base in a rebase, not a branch.
    assert_eq!(rows(&mut session)[1], "        origin/main");
    status(&mut session, StepKind::Rebase);
    session.press("RET");
    assert_eq!((session.editor.name(), line_of_cursor(&session)), ("a.txt", 2));
}

#[test]
fn a_conflict_from_the_disk_appears_and_goes() {
    let mut session = opened("one\ntwo\n");
    assert_eq!(rows(&mut session)[..2], ["one", "two"]);
    session.press("M->");
    session.write("<<<<<<< HEAD\n");
    session.write("=======\n>>>>>>> x");
    let screen = session.editor.screen(20, 80);
    assert_eq!(screen.rows[2].version, Some(Upper));
    session.press("DEL DEL DEL");
    assert_eq!(session.editor.screen(20, 80).rows[2].version, None);
}
