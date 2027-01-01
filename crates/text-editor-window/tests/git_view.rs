//! The `*git*` and the `*commit*` buffer, against a list of calls in place of a host.
#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod session;

use session::{Session, line};
use text_editor_protocol::{
    Answer, Area, Call, ChangeState, ChangedFile, ChosenPart, CommitContent, Diff, Discard, Draft,
    Event, FileId, GitStep, Hunk, HunkLine, HunkLineKind, LastCommit, Problem, Project, Repository,
    StageAct, StepKind, Stopped, Upstream,
};
use text_editor_window::{Part, Tone};

use Area::{Staged, Unstaged, Untracked};

/// Creates a block from its lines with their signs.
fn hunk(start: usize, lines: &str) -> Hunk {
    let line = |text: &str| {
        let kind = match text.chars().next() {
            Some('-') => HunkLineKind::Old,
            Some('+') => HunkLineKind::New,
            Some('\\') => HunkLineKind::Note,
            _ => HunkLineKind::Kept,
        };
        HunkLine { kind, text: text.into() }
    };
    let head = format!("@@ -{start},3 +{start},3 @@");
    Hunk { head, start, lines: lines.lines().map(line).collect() }
}

fn diff() -> Diff {
    let hunks = vec![hunk(1, " one\n-two\n+2\n three"), hunk(20, " x\n+y\n z")];
    Diff { notes: Vec::new(), hunks, is_divisible: true }
}

fn change(area: Area, path: &str, state: ChangeState, id: u64) -> ChangedFile {
    ChangedFile { area, path: path.into(), state, id, diff: None }
}

fn files() -> Vec<ChangedFile> {
    vec![
        change(Untracked, "new.txt", ChangeState::New, 1),
        change(Unstaged, "src/a.rs", ChangeState::Modified, 2),
        change(Unstaged, "src/b.rs", ChangeState::Deleted, 3),
        change(Staged, "c.rs", ChangeState::Renamed { from: "old.rs".into() }, 4),
    ]
}

fn repository(files: Vec<ChangedFile>) -> Repository {
    Repository {
        folder: "/work".into(),
        branch: Some("main".into()),
        last: Some(LastCommit { id: "a1b2c3d".into(), title: "Add a list".into() }),
        upstream: Some(Upstream { name: "origin/main".into(), distance: Some((2, 0)) }),
        files,
        ..Repository::default()
    }
}

/// Gives the last request for the state of the repository its answer.
fn tell(session: &mut Session, files: Vec<ChangedFile>) {
    let call = session.last(|call| matches!(call, Call::Repository { .. }));
    session.reply(call, Ok(Answer::Repository(Box::new(repository(files)))));
}

/// An editor that shows these changes.
fn status(files: Vec<ChangedFile>) -> Session {
    let mut session = Session::new();
    session.open(FileId(0), "/work/src/a.rs", "one\n2\nthree\n");
    session.press("C-x g");
    let call = Call::Repository { folder: "/work/src".into(), open: Vec::new() };
    assert_eq!(session.calls.last().unwrap().call, call);
    tell(&mut session, files);
    session
}

/// An editor with the visible diff of `src/a.rs`, with the cursor on the line with its name.
fn opened() -> Session {
    let mut session = status(files());
    session.press("n n TAB");
    let open = vec![(Unstaged, "src/a.rs".to_owned())];
    let call = Call::Repository { folder: "/work".into(), open };
    assert_eq!(session.calls.last().unwrap().call, call);
    let mut files = files();
    (files[1].diff, files[1].id) = (Some(diff()), 20);
    tell(&mut session, files);
    session
}

fn lines(session: &mut Session) -> Vec<String> {
    session.editor.screen(40, 80).rows.iter().map(line).collect()
}

/// Gives the open file another text on the disk.
fn reload(session: &mut Session, text: &str) {
    let effects = session.editor.hear(Event::DiskChanged { file: FileId(0), is_gone: false });
    session.take(effects);
    let call = session.last(|call| matches!(call, Call::Reload { .. }));
    session.reply(call, Ok(Answer::Text(text.into())));
}

/// The text of the line with the cursor.
fn here(session: &mut Session) -> String {
    let rows = session.editor.screen(40, 80).rows;
    line(rows.iter().find(|row| row.is_current).unwrap())
}

fn arranged(session: &Session) -> (StageAct, Vec<ChosenPart>) {
    match session
        .calls
        .iter()
        .rev()
        .map(|request| &request.call)
        .find(|call| !matches!(call, Call::Repository { .. }))
    {
        Some(Call::Arrange { folder, act, parts }) => {
            assert_eq!(folder, "/work");
            (*act, parts.clone())
        }
        other => panic!("{other:?}"),
    }
}

fn whole(area: Area, path: &str, id: u64) -> ChosenPart {
    ChosenPart { area, path: path.into(), id, lines: None }
}

fn part(lines: &[usize]) -> ChosenPart {
    ChosenPart { lines: Some(lines.into()), ..whole(Unstaged, "src/a.rs", 20) }
}

#[test]
fn a_color_value_in_a_diff_is_a_piece_of_its_own() {
    let mut session = opened();
    let mut files = files();
    let hunks = vec![hunk(1, "-old #101820;\n+new #ffffaa;")];
    files[1].diff = Some(Diff { notes: Vec::new(), hunks, is_divisible: true });
    session.press("g");
    tell(&mut session, files);
    let rows = session.editor.screen(40, 80).rows;
    let colored: Vec<_> = rows.iter().filter(|row| !row.swatches.is_empty()).collect();
    assert_eq!(colored.len(), 2);
    for (row, expected) in colored.into_iter().zip(["#101820", "#ffffaa"]) {
        let cells = &row.swatches[0].cells;
        let piece = row.pieces.iter().find(|piece| piece.cell == cells.start).unwrap();
        assert_eq!((piece.text.as_str(), cells.len()), (expected, 7));
        assert!(row.pieces.iter().any(|piece| piece.cell == cells.end && piece.text == ";"));
    }
}

#[test]
fn the_buffer_shows_the_branch_and_the_files() {
    let mut session = status(files());
    assert_eq!(
        lines(&mut session),
        [
            "Head:     main  Add a list",
            "Upstream: origin/main  2 ahead",
            "",
            "Untracked files (1)",
            "new.txt",
            "",
            "Unstaged changes (2)",
            "modified   src/a.rs",
            "deleted    src/b.rs",
            "",
            "Staged changes (1)",
            "renamed    old.rs -> c.rs",
        ]
    );
    let screen = session.editor.screen(40, 80);
    assert!(screen.is_listing);
    assert_eq!(screen.mode.to_string(), "U:%%-  *git*  All  Git:main  (Git)");
    let tones: Vec<_> = screen.rows[8].pieces.iter().map(|piece| piece.tone).collect();
    assert_eq!(tones, [Tone::Danger, Tone::Plain]);
    assert_eq!(screen.rows[6].pieces[0].tone, Tone::Head);
}

#[test]
fn a_repository_without_changes_says_so() {
    let mut session = status(Vec::new());
    assert_eq!(lines(&mut session)[2..], ["", "No changes"]);
    session.press("s");
    assert_eq!(session.editor.message(), "No change here");
}

#[test]
fn a_state_of_the_branch_has_its_words() {
    let mut session = status(Vec::new());
    session.press("g");
    let call = session.last(|call| matches!(call, Call::Repository { .. }));
    let upstream = Upstream { name: "origin/x".into(), distance: None };
    let stopped = Stopped {
        kind: StepKind::Merge,
        other: Some("other".into()),
        branch: None,
        commit: None,
        progress: None,
    };
    let state = Repository {
        branch: None,
        upstream: Some(upstream),
        stopped: Some(stopped),
        ..repository(Vec::new())
    };
    session.reply(call, Ok(Answer::Repository(Box::new(state))));
    assert_eq!(
        lines(&mut session)[..4],
        [
            "Head:     detached at a1b2c3d  Add a list",
            "Upstream: origin/x  does not exist any more",
            "Merging:  other",
            "          m m commits the merge, m a aborts it"
        ]
    );
    session.press("g");
    let call = session.last(|call| matches!(call, Call::Repository { .. }));
    let state = Repository { last: None, upstream: None, ..repository(Vec::new()) };
    session.reply(call, Ok(Answer::Repository(Box::new(state))));
    assert_eq!(lines(&mut session)[0], "Head:     main  no commits yet");
}

#[test]
fn a_folder_without_a_repository_shows_no_buffer() {
    let mut session = Session::with("text");
    session.press("C-x g");
    session.answer(Err(Problem::System("fatal: not a git repository".into())));
    assert_eq!(session.editor.message(), "This folder is not in a Git repository");
    assert_eq!(session.editor.name(), "a.rs");
}

#[test]
fn tab_shows_and_folds_the_changes() {
    let mut session = opened();
    assert_eq!(
        lines(&mut session)[6..17],
        [
            "Unstaged changes (2)",
            "modified   src/a.rs",
            "@@ -1,3 +1,3 @@",
            " one",
            "-two",
            "+2",
            " three",
            "@@ -20,3 +20,3 @@",
            " x",
            "+y",
            " z",
        ]
    );
    let rows = session.editor.screen(40, 80).rows;
    let tone = |row: usize| rows[row].pieces[0].tone;
    assert_eq!([8, 9, 10, 11].map(tone), [Tone::Quiet, Tone::Plain, Tone::Danger, Tone::New]);
    assert_eq!(here(&mut session), "modified   src/a.rs");
    // Inside a block, TAB folds the block.
    session.press("down down down TAB");
    assert_eq!(here(&mut session), "@@ -1,3 +1,3 @@\u{2026}");
    session.press("TAB p TAB");
    assert_eq!(lines(&mut session)[7..9], ["modified   src/a.rs", "deleted    src/b.rs"]);
    session.press("up TAB");
    assert_eq!(here(&mut session), "Unstaged changes (2)\u{2026}");
    assert_eq!(lines(&mut session)[7..9], ["", "Staged changes (1)"]);
    session.press("M-< TAB");
    assert_eq!(session.editor.message(), "Nothing to unfold here");
}

#[test]
fn n_and_p_go_to_the_next_file_or_block() {
    let mut session = opened();
    let mut found = Vec::new();
    for _ in 0..4 {
        session.press("n");
        found.push(here(&mut session));
    }
    assert_eq!(
        found,
        [
            "@@ -1,3 +1,3 @@",
            "@@ -20,3 +20,3 @@",
            "deleted    src/b.rs",
            "renamed    old.rs -> c.rs"
        ]
    );
    session.press("n");
    assert_eq!(session.editor.message(), "No more changes");
    session.press("p p");
    assert_eq!(here(&mut session), "@@ -20,3 +20,3 @@");
    session.press("M-< p");
    assert_eq!(session.editor.message(), "No changes above");
}

#[test]
fn an_act_works_on_the_change_at_the_cursor() {
    let mut session = opened();
    session.press("s");
    assert_eq!(arranged(&session), (StageAct::Stage, vec![whole(Unstaged, "src/a.rs", 20)]));
    // The block, also from one of its lines.
    session.press("n s");
    assert_eq!(arranged(&session), (StageAct::Stage, vec![part(&[0, 1, 2, 3])]));
    session.press("n down down s");
    assert_eq!(arranged(&session), (StageAct::Stage, vec![part(&[4, 5, 6])]));
    // The title of a section stands for all of its files.
    session.press("M-< down down down down down down s");
    let all = vec![whole(Unstaged, "src/a.rs", 20), whole(Unstaged, "src/b.rs", 3)];
    assert_eq!(arranged(&session), (StageAct::Stage, all));
    session.press("M-> u");
    assert_eq!(arranged(&session), (StageAct::Unstage, vec![whole(Staged, "c.rs", 4)]));
    session.press("s");
    assert_eq!(session.editor.message(), "This is staged already");
    session.press("p u");
    assert_eq!(session.editor.message(), "This is not staged");
    session.press("x");
    assert_eq!(session.editor.message(), "x is undefined here");
}

#[test]
fn an_act_works_on_the_selected_lines() {
    let mut session = opened();
    session.press("n down down C-SPC down s");
    assert_eq!(arranged(&session), (StageAct::Stage, vec![part(&[1])]));
    // A part of a line is enough, and the start of a line is not.
    session.press("C-g C-SPC C-f s");
    assert_eq!(arranged(&session), (StageAct::Stage, vec![part(&[2])]));
}

#[test]
fn a_heading_in_a_selection_stands_for_its_changes_unless_they_are_selected() {
    let mut session = opened();
    // From the name of the file to the first changed line.
    session.press("C-SPC down down down down s");
    assert_eq!(arranged(&session), (StageAct::Stage, vec![part(&[1])]));
    // Only the name.
    session.press("C-g M-< n n C-SPC C-e s");
    assert_eq!(arranged(&session), (StageAct::Stage, vec![whole(Unstaged, "src/a.rs", 20)]));
    // All changes of one file and the name of the next one.
    session.press("C-g C-a C-SPC n n n C-e s");
    let all = vec![whole(Unstaged, "src/a.rs", 20), whole(Unstaged, "src/b.rs", 3)];
    assert_eq!(arranged(&session), (StageAct::Stage, all));
    // Staged files beside them are left out.
    session.press("C-g C-a C-SPC M-> s");
    assert_eq!(arranged(&session), (StageAct::Stage, vec![whole(Unstaged, "src/b.rs", 3)]));
    // The selection ends with the act.
    assert!(session.editor.document().selections().primary().is_empty());
    session.press("p C-SPC M-> k");
    assert_eq!(session.editor.message(), "Select either staged or unstaged changes");
}

#[test]
fn a_file_without_single_parts_moves_as_a_whole() {
    let mut session = opened();
    let mut files = files();
    let is_divisible = false;
    (files[1].diff, files[1].id) = (Some(Diff { is_divisible, ..diff() }), 21);
    session.press("g");
    tell(&mut session, files);
    let count = session.calls.len();
    session.press("n s");
    let text = "src/a.rs changes only as a whole. Go to the line with its name";
    assert_eq!((session.editor.message(), session.calls.len()), (text, count));
    session.press("p s");
    assert_eq!(arranged(&session).1, [whole(Unstaged, "src/a.rs", 21)]);
}

#[test]
fn after_an_act_the_buffer_reads_the_state_again() {
    let mut session = opened();
    session.press("n s");
    let call = session.last(|call| matches!(call, Call::Arrange { .. }));
    session.reply(call, Ok(Answer::Done));
    assert_eq!(session.editor.message(), "Staged 2 lines in src/a.rs");
    let mut files = files();
    let rest = Diff { hunks: vec![hunk(20, " x\n+y\n z")], ..diff() };
    (files[1].diff, files[1].id) = (Some(rest), 22);
    tell(&mut session, files.clone());
    // The next block has taken the place of the staged one.
    assert_eq!(here(&mut session), "@@ -20,3 +20,3 @@");
    files.remove(1);
    session.press("g");
    tell(&mut session, files.clone());
    assert_eq!(here(&mut session), "deleted    src/b.rs");
    files.remove(1);
    session.press("g");
    tell(&mut session, files.clone());
    assert_eq!(here(&mut session), "Staged changes (1)");
    files.pop();
    session.press("g");
    tell(&mut session, files);
    assert_eq!(here(&mut session), "Untracked files (1)");
}

#[test]
fn an_older_view_is_read_again() {
    let mut session = opened();
    session.press("s");
    session.answer(Err(Problem::Outdated));
    let text = "The files are different now. Nothing has changed, look again";
    assert_eq!(session.editor.message(), text);
    assert!(matches!(session.calls.last().unwrap().call, Call::Repository { .. }));
    // Only the answer to the last request counts.
    let old = session.calls.last().unwrap().id;
    session.press("g");
    session.reply(old, Ok(Answer::Repository(Box::new(repository(Vec::new())))));
    assert_eq!(here(&mut session), "modified   src/a.rs");
}

#[test]
fn a_discard_names_the_changes_and_asks() {
    let mut session = opened();
    let label = |session: &Session| session.editor.prompt().unwrap().label.clone();
    session.press("k");
    assert_eq!(label(&session), "Discard the changes in src/a.rs? (y/n) ");
    session.press("n");
    assert!(session.editor.prompt().is_none());
    session.press("n k");
    assert_eq!(label(&session), "Discard 2 lines in src/a.rs? (y/n) ");
    session.press("y");
    assert_eq!(arranged(&session), (StageAct::Discard, vec![part(&[0, 1, 2, 3])]));
    let call = session.last(|call| matches!(call, Call::Arrange { .. }));
    session.reply(call, Ok(Answer::Done));
    let text = "Discarded 2 lines in src/a.rs. A copy stays for 30 days";
    assert_eq!(session.editor.message(), text);
    session.press("M-< n C-SPC n n n n C-e k");
    let text = "Restore src/b.rs, and move new.txt to the recycle bin? (y/n) ";
    assert_ne!(label(&session), text, "the first file is in the selection too");
    assert_eq!(
        label(&session),
        "Discard the changes in src/a.rs, restore src/b.rs and move new.txt to the recycle bin? \
         (y/n) "
    );
    session.press("n");
}

/// The file on the disk is another one after a discard, and the user has to see where the text is.
#[test]
fn the_message_of_a_discard_stays_when_the_file_is_loaded_again() {
    let mut session = after_a_discard();
    reload(&mut session, "one\ntwo\nthree\n");
    let text = "Discarded src/a.rs. A copy stays for 30 days";
    assert_eq!(session.editor.message(), text);
    // A later message is about a change of another program.
    session.press("n");
    reload(&mut session, "four\n");
    assert_eq!(session.editor.message(), "Reloaded a.rs");
}

/// The discard deletes a new file, which is no news then.
#[test]
fn the_message_of_a_discard_stays_when_the_file_is_gone() {
    let mut session = status(vec![change(Untracked, "src/a.rs", ChangeState::New, 1)]);
    session.press("n k y");
    let call = session.last(|call| matches!(call, Call::Arrange { .. }));
    session.reply(call, Ok(Answer::Done));
    let text = session.editor.message().to_owned();
    assert!(text.contains("src/a.rs"), "{text}");
    let gone = || Event::DiskChanged { file: FileId(0), is_gone: true };
    let effects = session.editor.hear(gone());
    session.take(effects);
    assert_eq!(session.editor.message(), text);
    session.press("up");
    let effects = session.editor.hear(gone());
    session.take(effects);
    assert_eq!(session.editor.message(), "a.rs was deleted on disk");
}

/// Discards `src/a.rs` as a whole, and returns the session after the answer of the host.
fn after_a_discard() -> Session {
    let mut session = opened();
    session.press("k y");
    let call = session.last(|call| matches!(call, Call::Arrange { .. }));
    session.reply(call, Ok(Answer::Discarded { id: "9-1".into() }));
    assert_eq!(session.editor.message(), "Discarded src/a.rs. A copy stays for 30 days");
    session
}

fn undo_of(id: &str) -> Call {
    Call::Git { folder: "/work".into(), step: GitStep::UndoDiscard { id: id.into() } }
}

#[test]
fn an_undo_brings_the_last_discard_back() {
    let mut session = after_a_discard();
    session.press("C-/");
    assert_eq!(session.calls.last().unwrap().call, undo_of("9-1"));
    session.answer(Ok(Answer::Restored { paths: vec!["src/a.rs".into()] }));
    assert_eq!(session.editor.message(), "Brought back src/a.rs");
    // The view shows the change again.
    assert!(matches!(session.calls.last().unwrap().call, Call::Repository { .. }));
    // The next undo is about an earlier discard, so it asks.
    session.press("C-z");
    let last = Call::Git { folder: "/work".into(), step: GitStep::LastDiscard };
    assert_eq!(session.calls.last().unwrap().call, last);
}

#[test]
fn an_undo_of_an_older_discard_asks_first() {
    let mut session = status(files());
    let last = Call::Git { folder: "/work".into(), step: GitStep::LastDiscard };
    let paths = vec!["src/a.rs".into(), "new/".into()];
    for (age, ago) in [
        (3, "just now"),
        (60, "1 minute ago"),
        (7_300, "2 hours ago"),
        (90_000, "1 day ago"),
        (30 * 86_400, "30 days ago"),
    ] {
        session.press("C-z");
        assert_eq!(session.calls.last().unwrap().call, last);
        let discard = Discard { id: "5-1".into(), paths: paths.clone(), age };
        session.answer(Ok(Answer::LastDiscard(Some(discard))));
        let label = format!("Bring back src/a.rs and new/, discarded {ago}? (y/n) ");
        assert_eq!(session.editor.prompt().unwrap().label, label);
        session.press("n");
    }
    assert_eq!(session.calls.last().unwrap().call, last);
    session.press("C-z");
    let discard = Discard { id: "5-1".into(), paths, age: 0 };
    session.answer(Ok(Answer::LastDiscard(Some(discard))));
    session.press("y");
    assert_eq!(session.calls.last().unwrap().call, undo_of("5-1"));
    session.answer(Err(Problem::System("src/a.rs is different now".into())));
    assert_eq!(session.editor.message(), "src/a.rs is different now");
    // The place of the old text is too long for a message, so it is in the pane below.
    session.press("C-z y");
    let discard = Discard { id: "5-1".into(), paths: vec!["src/a.rs".into()], age: 0 };
    session.answer(Ok(Answer::LastDiscard(Some(discard))));
    session.press("y");
    let reason = "src/a.rs is different now, so the old text does not fit";
    let output = "The old text stays here:\n\n/data/discarded/5-1.patch".into();
    session.answer(Err(Problem::GitFailed { reason: reason.into(), output, is_clear: false }));
    assert_eq!(session.editor.message(), reason);
    let below = session.editor.screen(40, 80).documentation.unwrap();
    assert_eq!((below.mode.name.as_str(), below.mode.is_active), ("*git output*", false));
    assert_eq!(line(&below.rows[2]), "/data/discarded/5-1.patch");
    session.press("C-z");
    session.answer(Ok(Answer::LastDiscard(None)));
    assert_eq!(session.editor.message(), "There are no discarded changes");
}

/// The user expects that an undo is about the last act, so a discard before it needs the question.
#[test]
fn an_undo_after_another_act_asks_first() {
    let mut session = after_a_discard();
    session.press("M-< n n n s");
    let call = session.last(|call| matches!(call, Call::Arrange { .. }));
    session.reply(call, Ok(Answer::Done));
    session.press("C-z");
    assert!(matches!(
        session.calls.last().unwrap().call,
        Call::Git { step: GitStep::LastDiscard, .. }
    ));
}

#[test]
fn an_undo_does_not_touch_a_file_with_unsaved_text() {
    let mut session = after_a_discard();
    session.press("C-x b a . r s RET x C-x g");
    tell(&mut session, files());
    let count = session.calls.len();
    session.press("C-z");
    assert_eq!(session.editor.message(), "Save src/a.rs first");
    assert_eq!(session.calls.len(), count);
}

#[test]
fn an_undo_waits_for_the_trust() {
    let mut session = after_a_discard();
    session.press("C-z");
    let project = Project { folder: "/work".into(), has_subfolders: true };
    session.answer(Err(Problem::NotTrusted { project, program: "Git".into() }));
    tell(&mut session, files());
    assert!(session.editor.screen(40, 80).has_question);
    session.press("C-c y");
    let undo = session.last(|call| *call == undo_of("9-1"));
    session.reply(undo, Ok(Answer::Restored { paths: vec!["src/a.rs".into()] }));
    assert_eq!(session.editor.message(), "Brought back src/a.rs");
}

#[test]
fn a_question_has_one_line_and_shows_a_folder_with_a_slash() {
    let new = |path: &str, state| change(Untracked, path, state, 1);
    let folder = new("data", ChangeState::NewFolder);
    let mut session = status(vec![folder, new("a\nb\u{202e}", ChangeState::New)]);
    session.press("M-< down down down k");
    let label = session.editor.prompt().unwrap().label.clone();
    let shown = line(&session.editor.screen(40, 80).rows[5]);
    assert!(!shown.contains(['\n', '\u{202e}']), "{shown:?}");
    assert_eq!(label, format!("Move data/ and {shown} to the recycle bin? (y/n) "));
}

#[test]
fn a_file_with_unsaved_text_has_to_be_saved_first() {
    let mut session = status(files());
    session.press("C-x b RET x C-x b RET");
    tell(&mut session, files());
    session.press("M-< n n s");
    assert_eq!(session.editor.message(), "Save src/a.rs first");
    session.press("k");
    assert_eq!(session.editor.message(), "Save src/a.rs first");
    assert!(session.editor.prompt().is_none());
}

#[test]
fn a_conflict_with_marks_asks_before_it_is_staged() {
    let conflict = |has_marks| vec![change(Unstaged, "a", ChangeState::Conflict { has_marks }, 1)];
    let mut session = status(conflict(true));
    session.press("n s");
    let label = &session.editor.prompt().unwrap().label;
    assert_eq!(label, "a still has conflict marks. Stage it? (y/n) ");
    session.press("y");
    assert_eq!(arranged(&session), (StageAct::Stage, vec![whole(Unstaged, "a", 1)]));
    session.press("g");
    tell(&mut session, conflict(false));
    let count = session.calls.len();
    session.press("s");
    assert!(session.editor.prompt().is_none());
    assert_eq!(session.calls.len(), count + 1);
}

#[test]
fn an_act_waits_for_the_trust_of_the_user() {
    let mut session = status(files());
    session.press("n s");
    let project = Project { folder: "/work".into(), has_subfolders: true };
    let refused = Problem::NotTrusted { project: project.clone(), program: "Git".into() };
    let call = session.last(|call| matches!(call, Call::Arrange { .. }));
    session.reply(call, Err(refused));
    tell(&mut session, files());
    let screen = session.editor.screen(40, 80);
    assert!(screen.has_question, "{}", screen.bottom);
    assert_eq!(screen.documentation.unwrap().mode.name, "*trust*");
    let count = session.calls.len();
    session.press("C-c y");
    assert!(matches!(session.calls[count].call, Call::Trust { .. }));
    assert_eq!(session.calls.len(), count + 2);
    assert_eq!(arranged(&session), (StageAct::Stage, vec![whole(Untracked, "new.txt", 1)]));
}

#[test]
fn enter_opens_the_file_at_the_line() {
    let mut session = opened();
    session.press("n n down down C-f RET");
    assert_eq!(session.editor.name(), "a.rs");
    // The file has fewer lines than the diff in this test, so another file shows the place.
    let mut files = files();
    files[1] = ChangedFile { path: "d.rs".into(), id: 5, diff: Some(diff()), ..files[1].clone() };
    session.press("C-x b RET");
    tell(&mut session, files.clone());
    session.press("M-< n n TAB n RET");
    let call = Call::Open { path: "/work/d.rs".into() };
    assert_eq!(session.calls.last().unwrap().call, call);
    let text = "one\n2\nthree\n";
    session.answer(Ok(Answer::Opened {
        file: FileId(1),
        path: "/work/d.rs".into(),
        text: text.into(),
    }));
    let place = |session: &Session| session.editor.document().selections().cursor();
    // The block stands for its first change.
    assert_eq!((session.editor.name(), place(&session)), ("d.rs", 4));
    session.press("C-x b RET");
    tell(&mut session, files);
    session.press("down down down down C-f C-f C-f RET");
    assert_eq!(place(&session), text.find("ree").unwrap());
}

#[test]
fn enter_lists_a_folder_and_misses_a_deleted_file() {
    let folder = change(Untracked, "notes", ChangeState::NewFolder, 1);
    let mut session = status(vec![folder, change(Unstaged, "gone", ChangeState::Deleted, 2)]);
    assert_eq!(lines(&mut session)[4], "notes/");
    session.press("n TAB");
    assert_eq!(session.editor.message(), "RET lists this folder");
    session.press("RET");
    assert_eq!(session.calls.last().unwrap().call, Call::List { path: "/work/notes".into() });
    session.press("C-g n RET");
    assert_eq!(session.editor.message(), "gone is deleted");
}

#[test]
fn q_leaves_the_buffer_and_it_stays_open() {
    let mut session = status(files());
    session.press("q");
    assert_eq!(session.editor.name(), "a.rs");
    session.press("C-x b");
    let label = session.editor.screen(40, 80).hint.unwrap().rest;
    assert!(label.contains("*git*"), "{label}");
    session.press("RET");
    assert_eq!(session.editor.name(), "*git*");
    // The state is read again when the window gets the focus.
    let count = session.calls.len();
    let effects = session.editor.look();
    session.take(effects);
    assert!(session.calls[count..].iter().any(|own| matches!(own.call, Call::Repository { .. })));
    assert!(!session.editor.is_modified());
}

#[test]
fn a_search_in_the_buffer_keeps_its_lines() {
    let mut session = opened();
    session.press("g C-s");
    session.write("thr");
    tell(&mut session, Vec::new());
    assert_eq!(here(&mut session), " three");
    session.press("RET");
    tell(&mut session, Vec::new());
    assert_eq!(lines(&mut session).last().unwrap(), "No changes");
}

/// The labels stand for the lines that the user saw when they appeared.
#[test]
fn the_labels_for_a_jump_keep_the_lines_of_the_buffer() {
    let mut session = opened();
    session.press("M-<");
    assert_eq!(here(&mut session), "Head:     main  Add a list");
    session.press("g C-' s r");
    let labels: Vec<_> =
        session.editor.screen(40, 80).rows.into_iter().flat_map(|row| row.labels).collect();
    assert_eq!(labels.len(), 2, "one for each name in src");
    tell(&mut session, Vec::new());
    session.press(&labels[1].text);
    assert_eq!(here(&mut session), "deleted    src/b.rs");
    tell(&mut session, Vec::new());
    assert_eq!(lines(&mut session).last().unwrap(), "No changes");
}

#[test]
fn a_view_that_arrives_during_a_prompt_appears_after_it() {
    let mut session = Session::with("text");
    session.press("C-x g M-x");
    tell(&mut session, files());
    assert_eq!(session.editor.name(), "a.rs");
    session.press("C-g");
    assert_eq!(session.editor.name(), "*git*");
}

#[test]
fn a_command_of_the_view_works_only_there() {
    let mut session = Session::with("text");
    session.press("M-x");
    session.write("changes-stage");
    session.press("RET");
    assert_eq!(session.editor.message(), "This command works only in the *git* buffer");
    session.press("M-x");
    session.write("commit-finish");
    session.press("RET");
    assert_eq!(session.editor.message(), "This command works only in the *commit* buffer");
}

fn draft(message: &str, id: u64) -> Draft {
    let file =
        ChangedFile { diff: Some(diff()), ..change(Staged, "c.rs", ChangeState::Modified, 0) };
    Draft { message: message.into(), id, pushed_to: None, files: vec![file] }
}

fn asked_for(session: &Session, content: CommitContent) {
    let call = Call::Draft { folder: "/work".into(), content };
    assert_eq!(session.calls.last().unwrap().call, call);
}

/// An editor with an open message for the staged changes.
fn writing() -> Session {
    let mut session = status(files());
    session.press("c c");
    asked_for(&session, CommitContent::Staged);
    session.answer(Ok(Answer::Draft(draft("", 7))));
    session
}

#[test]
fn a_commit_has_the_message_from_its_own_buffer() {
    let mut session = writing();
    let screen = session.editor.screen(40, 80);
    assert_eq!(
        screen.mode.to_string(),
        "U:---  *commit*  All  (1,1)  Git:main  (Commit message Wrap)"
    );
    let below = screen.documentation.unwrap();
    assert_eq!(
        below.rows.iter().take(4).map(line).collect::<Vec<_>>(),
        ["Staged changes (1)", "modified   c.rs", "@@ -1,3 +1,3 @@", " one"]
    );
    assert_eq!(below.rows[4].pieces[0].tone, Tone::Danger);
    assert_eq!((below.mode.name.as_str(), below.mode.is_active), ("*diff*", false));
    session.press("C-c C-c");
    assert_eq!(session.editor.message(), "The message is empty");
    session.write("Count");
    session.press("RET");
    session.write("#1");
    session.press("C-c C-c");
    let message = "Count\n#1".to_owned();
    let (folder, content) = ("/work".to_owned(), CommitContent::Staged);
    let call = Call::CommitDraft { folder, content, id: 7, message };
    assert_eq!(session.calls.last().unwrap().call, call);
    let count = session.calls.len();
    session.press("C-c C-c");
    assert_eq!((session.editor.message(), session.calls.len()), ("The commit is running", count));
    session.answer(Ok(Answer::Committed { summary: "abc Count".into() }));
    assert_eq!(session.editor.message(), "Committed abc Count");
    assert_eq!(session.editor.name(), "*git*");
    let screen = session.editor.screen(40, 80);
    assert_eq!(screen.documentation, None);
    assert!(matches!(session.calls.last().unwrap().call, Call::Repository { .. }));
}

#[test]
fn a_canceled_message_comes_back() {
    let mut session = writing();
    session.press("C-c C-k");
    assert_eq!((session.editor.message(), session.editor.name()), ("Canceled", "*git*"));
    session.press("c c");
    session.answer(Ok(Answer::Draft(draft("", 7))));
    session.write("Count");
    session.press("C-c C-k");
    assert_eq!(session.editor.message(), "Canceled. The text comes back with c c");
    // The last commit has a message of its own.
    session.press("c a");
    asked_for(&session, CommitContent::Amended);
    session.answer(Ok(Answer::Draft(draft("Add a list", 8))));
    assert_eq!(session.text(), "Add a list");
    session.press("C-c C-k c c");
    session.answer(Ok(Answer::Draft(draft("", 9))));
    assert_eq!(session.text(), "Count");
    assert!(session.editor.is_modified());
    session.press("C-x k");
    let label = &session.editor.prompt().unwrap().label;
    assert_eq!(label, "*commit* is without a commit. Discard it (d) or cancel (n)? ");
    session.press("d");
    assert_eq!(session.editor.name(), "*git*");
    assert_eq!(session.editor.screen(40, 80).documentation, None);
}

#[test]
fn a_commit_without_staged_changes_offers_all_changes() {
    let mut session = status(files());
    let nothing = Draft { files: Vec::new(), ..draft("", 1) };
    session.press("c c");
    session.answer(Ok(Answer::Draft(nothing.clone())));
    let label = &session.editor.prompt().unwrap().label;
    let text = "Nothing is staged. Commit all 2 changed files, but not the new new.txt? (y/n) ";
    assert_eq!(label, text);
    session.press("y");
    asked_for(&session, CommitContent::Tracked);
    session.answer(Ok(Answer::Draft(draft("", 2))));
    let below = session.editor.screen(40, 80).documentation.unwrap();
    assert_eq!(line(&below.rows[0]), "All changes in tracked files (1)");
    let mut session = status(vec![files().remove(0)]);
    session.press("c c");
    session.answer(Ok(Answer::Draft(nothing.clone())));
    assert_eq!(session.editor.message(), "Nothing is staged, and only new files are here");
    let mut session = status(Vec::new());
    session.press("c c");
    session.answer(Ok(Answer::Draft(nothing)));
    assert_eq!(session.editor.message(), "There are no changes to commit");
}

#[test]
fn a_change_of_a_pushed_commit_asks_first() {
    let mut session = status(files());
    let pushed = Draft { pushed_to: Some("origin/main".into()), ..draft("Add a list", 1) };
    session.press("c a");
    session.answer(Ok(Answer::Draft(pushed.clone())));
    let label = &session.editor.prompt().unwrap().label;
    assert_eq!(label, "The last commit is already on origin/main. Change it anyway? (y/n) ");
    session.press("n");
    assert_eq!(session.editor.name(), "*git*");
    session.press("c a");
    session.answer(Ok(Answer::Draft(pushed)));
    session.press("y");
    assert_eq!((session.editor.name(), session.text().as_str()), ("*commit*", "Add a list"));
}

#[test]
fn a_commit_of_other_changes_shows_them_first() {
    let mut session = writing();
    session.write("Count");
    session.press("C-c C-c");
    session.answer(Err(Problem::Outdated));
    asked_for(&session, CommitContent::Staged);
    let changed = Draft { files: Vec::new(), ..draft("", 8) };
    session.answer(Ok(Answer::Draft(changed)));
    let text = "The changes are different now. Look at them and commit again";
    assert_eq!((session.editor.message(), session.text().as_str()), (text, "Count"));
    let below = session.editor.screen(40, 80).documentation.unwrap();
    assert_eq!(line(&below.rows[0]), "Staged changes (0)");
    session.press("C-c C-c");
    let last = &session.calls.last().unwrap().call;
    assert!(matches!(last, Call::CommitDraft { id: 8, .. }), "{last:?}");
}

/// The program that changed the staged files can also have changed an open file. The editor loads it
/// after the answer about the commit, and the user still has to see why there is no commit.
#[test]
fn the_reason_for_no_commit_stays_when_a_file_is_loaded_again() {
    let mut session = writing();
    session.write("Count");
    session.press("C-c C-c");
    session.answer(Err(Problem::Outdated));
    session.answer(Ok(Answer::Draft(Draft { files: Vec::new(), ..draft("", 8) })));
    reload(&mut session, "one\ntwo\nthree\n");
    let text = "The changes are different now. Look at them and commit again";
    assert_eq!((session.editor.name(), session.editor.message()), ("*commit*", text));
    // Without a message, the next change of the file is told.
    session.press("C-f");
    reload(&mut session, "four\n");
    assert_eq!(session.editor.message(), "Reloaded a.rs");
}

#[test]
fn the_output_of_a_hook_is_above_the_changes() {
    let mut session = writing();
    session.write("Count");
    session.press("C-c C-c");
    let reason = "Not committed. A hook or Git stopped it: a.rs is not formatted";
    let output = "a.rs is not formatted\nRun cargo fmt".into();
    session.answer(Err(Problem::GitFailed { reason: reason.into(), output, is_clear: false }));
    assert_eq!(session.editor.message(), reason);
    assert_eq!((session.editor.name(), session.text().as_str()), ("*commit*", "Count"));
    let below = session.editor.screen(40, 80).documentation.unwrap();
    let below: Vec<_> = below.rows.iter().take(4).map(line).collect();
    assert_eq!(below, ["a.rs is not formatted", "Run cargo fmt", "", "Staged changes (1)"]);
}

#[test]
fn a_commit_waits_for_the_trust_of_the_user() {
    let mut session = writing();
    session.write("Count");
    session.press("C-c C-c");
    let project = Project { folder: "/work".into(), has_subfolders: true };
    session.answer(Err(Problem::NotTrusted { project, program: "Git".into() }));
    let below = session.editor.screen(40, 80).documentation.unwrap();
    assert_eq!(below.mode.name, "*trust*");
    session.press("C-c y");
    let call = session.last(|call| matches!(call, Call::Trust { .. }));
    session.reply(call, Ok(Answer::Path("/work".into())));
    let last = &session.calls.last().unwrap().call;
    assert!(matches!(last, Call::CommitDraft { message, .. } if message == "Count"), "{last:?}");
    assert_eq!(session.editor.screen(40, 80).documentation.unwrap().mode.name, "*diff*");
}

#[test]
fn a_long_title_has_a_quiet_end() {
    let mut session = writing();
    session.write(&"a".repeat(72));
    assert_eq!(session.editor.screen(40, 90).rows[0].parts.len(), 1);
    session.write("bc");
    session.press("RET");
    session.write(&"d".repeat(80));
    let rows = session.editor.screen(40, 90).rows;
    let parts: Vec<_> = rows[0].parts.iter().map(|part| (part.cell, part.text.len())).collect();
    assert_eq!(parts, [(0, 72), (72, 2)]);
    assert!(rows[0].parts[0].kind.is_none() && rows[0].parts[1].kind.is_some());
    assert_eq!(rows[1].parts.len(), 1);
}

#[test]
fn a_title_with_two_rows_is_gray_after_the_same_letter() {
    let mut session = writing();
    // The first row has 11 words with 55 letters, and the 72nd letter is the second one of a word.
    session.write(&"word ".repeat(16));
    let rows = session.editor.screen(40, 58).rows;
    assert_eq!((rows[0].next, rows[0].parts.len()), (Some(55), 1));
    let parts = |parts: &[Part]| -> Vec<_> {
        parts.iter().map(|part| (part.cell, part.text.clone(), part.kind.is_some())).collect()
    };
    let expected = [(0, "word word word wo".into(), false), (17, "rd word ".into(), true)];
    assert_eq!(parts(&rows[1].parts), expected);
}

#[test]
fn a_change_in_an_earlier_message_keeps_its_rows() {
    let mut session = status(files());
    session.press("c a");
    asked_for(&session, CommitContent::Amended);
    let text = format!("Title\n\n{}\n\nEnd", "word ".repeat(30));
    session.answer(Ok(Answer::Draft(draft(&text, 7))));
    let rows = |session: &mut Session| -> Vec<_> {
        session.editor.screen(40, 58).rows.iter().map(|row| (row.line, row.start)).collect()
    };
    let expected = [(1, 0), (2, 0), (3, 0), (3, 55), (3, 110), (4, 0), (5, 0)];
    assert_eq!(rows(&mut session), expected);
    session.press("RET");
    let below = expected.map(|(line, start)| (line + 1, start));
    assert_eq!(rows(&mut session), [vec![(1, 0)], below.to_vec()].concat());
}

#[test]
fn the_changes_stay_below_the_message_alone() {
    let mut session = writing();
    let below = |session: &mut Session| session.editor.screen(40, 80).documentation;
    session.press("C-x b RET");
    assert_eq!((below(&mut session), session.editor.name()), (None, "*git*"));
    session.press("C-x b RET");
    assert_eq!(session.editor.name(), "*commit*");
    assert!(below(&mut session).is_some());
    session.press("C-x C-s");
    assert_eq!(session.editor.message(), "C-c C-c commits with this message");
    // The pane can have the keyboard focus, and the message can be sent from there.
    session.write("Count");
    session.press("C-x o n");
    assert!(
        session.editor.message().starts_with("Press q to close"),
        "{}",
        session.editor.message()
    );
    session.press("C-c C-c");
    assert!(matches!(session.calls.last().unwrap().call, Call::CommitDraft { .. }));
    session.press("q");
    assert_eq!((below(&mut session), session.editor.name()), (None, "*commit*"));
}

#[test]
fn a_line_that_is_cut_off_has_a_mark_on_that_side() {
    let mut session = opened();
    session.editor.set_size(40, 12);
    let cuts = |session: &mut Session| -> Vec<_> {
        let rows = session.editor.screen(40, 12).rows;
        rows.iter().map(|row| (line(row).is_empty(), row.fringe.is_cut)).collect()
    };
    let start = cuts(&mut session);
    assert!(start.contains(&(false, [false, true])) && start.contains(&(true, [false, false])));
    session.press("C-e");
    let end = cuts(&mut session);
    // The short lines have nothing visible except the mark.
    assert!(
        end.contains(&(false, [true, false])) && end.contains(&(true, [true, false])),
        "{end:?}"
    );
}
