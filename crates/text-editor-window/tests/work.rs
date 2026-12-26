//! Marks and work on files in a listing, against a list of calls in place of a host.
#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod session;

use session::Session;
use session::listing::{file, folder, here, lines, listed, listing, names, show};
use text_editor_protocol::{Answer, Call, Event, FileId, Problem, Step, Work};
use text_editor_window::{Effect, Tone};

const HOME: &str = "/home/work/";

fn path(name: &str) -> String {
    format!("{HOME}{name}")
}

fn paths(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| path(name)).collect()
}

fn copy(from: &str, to: &str) -> Step {
    Step::Copy { from: path(from), to: path(to) }
}

fn moved(from: &str, to: &str) -> Step {
    Step::Move { from: path(from), to: path(to) }
}

fn delete(name: &str) -> Step {
    Step::Delete { path: path(name) }
}

fn bottom(session: &mut Session) -> String {
    session.editor.screen(20, 60).bottom
}

/// The first two cells of each file, which have the mark.
fn marks(session: &mut Session) -> String {
    lines(session)[1..].iter().map(|line| line.chars().next().unwrap()).collect()
}

/// The work of the last call for a plan, which gets an answer.
fn plan(session: &mut Session, answer: Result<Vec<Step>, &str>) -> Work {
    let id = session.last(|call| matches!(call, Call::Plan { .. }));
    let request = session.calls.iter().find(|request| request.id == id).unwrap();
    let Call::Plan { work } = request.call.clone() else { panic!("{request:?}") };
    let answer = answer.map(Answer::Plan).map_err(|reason| Problem::System(reason.into()));
    session.reply(id, answer);
    work
}

/// Ends the last work with an answer, and returns its steps.
fn finish(session: &mut Session, answer: Result<Answer, Problem>) -> Vec<Step> {
    let id = session.last(|call| matches!(call, Call::Work { .. }));
    let request = session.calls.iter().find(|request| request.id == id).unwrap();
    let Call::Work { steps } = request.call.clone() else { panic!("{request:?}") };
    session.reply(id, answer);
    steps
}

const fn worked(work: u64) -> Answer {
    Answer::Worked { work, problem: None }
}

/// Gives the listing its files again after a work.
fn renew(session: &mut Session, names: &[&str]) {
    let items = names.iter().map(|name| file(name, 1, 0)).collect();
    let id = session.last(|call| matches!(call, Call::List { path } if path == "/home/work"));
    session.reply(id, Ok(listed("/home/work", items)));
}

#[test]
fn marks_are_set_and_go_away() {
    let mut session = listing();
    session.press("m n m");
    assert_eq!(marks(&mut session), "* * ");
    assert_eq!(here(&session), "b10.rs");
    session.press("DEL u");
    assert_eq!(marks(&mut session), "*   ");
    session.press("t");
    assert_eq!(marks(&mut session), " ***");
    session.press("M-< n d");
    assert_eq!(marks(&mut session), "D***");
    session.press("U");
    assert_eq!(marks(&mut session), "    ");
    session.press("* /");
    assert_eq!(marks(&mut session), "*   ");
    session.press("M-< m");
    assert_eq!(session.editor.message(), "No file on this line");
}

#[test]
fn a_mark_gives_the_name_a_color() {
    let mut session = listing();
    session.press("n m d");
    let rows = session.editor.screen(20, 60).rows;
    let tones = |row: usize| -> Vec<_> {
        rows[row].pieces.iter().take(2).map(|piece| (piece.text.as_str(), piece.tone)).collect()
    };
    assert_eq!(tones(2), [("*", Tone::Changed), ("a.rs", Tone::Changed)]);
    assert_eq!(tones(3), [("D", Tone::Danger), ("b9.rs", Tone::Danger)]);
    assert_eq!(tones(4)[0], ("b10.rs", Tone::Plain));
}

#[test]
fn a_selection_is_marked_as_a_whole() {
    let mut session = listing();
    session.press("n C-SPC n n m");
    assert_eq!(marks(&mut session), " ** ");
    assert_eq!(here(&session), "b10.rs");
    session.press("C-SPC p u");
    assert_eq!(marks(&mut session), " *  ");
}

#[test]
fn a_mark_stays_with_its_file() {
    let mut session = listing();
    session.press("n m s");
    assert_eq!(names(&mut session), ["src", "a.rs", "b10.rs", "b9.rs"]);
    assert_eq!(marks(&mut session), " *  ");
    session.press("g");
    renew(&mut session, &["0", "a.rs"]);
    assert_eq!(marks(&mut session), " *");
    session.press("g");
    renew(&mut session, &["0"]);
    session.press("g");
    renew(&mut session, &["0", "a.rs"]);
    assert_eq!(marks(&mut session), "  ", "a file that is gone loses its mark");
}

#[test]
fn an_undo_takes_marks_back_one_by_one() {
    let mut session = listing();
    session.press("m m U");
    session.press("C-/");
    assert_eq!(marks(&mut session), "**  ");
    session.press("C-/ C-/");
    assert_eq!(marks(&mut session), "    ");
    session.press("C-/");
    assert_eq!(session.editor.message(), "Nothing to undo");
}

#[test]
fn a_copy_shows_its_targets_before_a_yes() {
    let mut session = listing();
    session.press("n m m C");
    assert_eq!(bottom(&mut session), "Copy 2 files to: ");
    session.write("src");
    session.press("RET");
    let steps = vec![copy("a.rs", "src/a.rs"), copy("b9.rs", "src/b9.rs")];
    let work = plan(&mut session, Ok(steps.clone()));
    assert_eq!(work, Work::Copy { paths: paths(&["a.rs", "b9.rs"]), to: path("src") });
    assert_eq!(bottom(&mut session), "Copy 2 files? (y/n) ");
    let shown = lines(&mut session);
    assert_eq!(shown[2], "* a.rs    \u{2192} src/a.rs");
    assert_eq!(shown[4], "  b10.rs   2.0k  Sep 11  2001");
    assert!(!session.calls.iter().any(|request| matches!(request.call, Call::Work { .. })));

    session.press("y");
    assert_eq!(session.editor.message(), "Copying 2 files");
    assert_eq!(finish(&mut session, Ok(worked(0))), steps);
    assert_eq!(session.editor.message(), "Copied 2 files");
    assert_eq!(marks(&mut session), "    ");
    assert!(lines(&mut session)[2].contains("700"), "the plan is gone");
    let calls = session.calls.iter().rev().map(|request| &request.call);
    assert!(calls.take(2).any(|call| matches!(call, Call::List { .. })));
}

#[test]
fn a_no_changes_nothing() {
    for no in ["n", "C-g"] {
        let mut session = listing();
        session.press("n D");
        plan(&mut session, Ok(vec![delete("a.rs")]));
        assert_eq!(bottom(&mut session), "Move a.rs to the recycle bin? (y/n) ");
        assert_eq!(lines(&mut session)[2], "  a.rs    \u{2192} recycle bin");
        // Other letters are no answer.
        session.press("x");
        assert!(session.editor.prompt().is_some());
        session.press(no);
        assert!(session.editor.prompt().is_none());
        assert!(lines(&mut session)[2].contains("700"));
        assert!(!session.calls.iter().any(|request| matches!(request.call, Call::Work { .. })));
    }
}

#[test]
fn a_plan_can_be_read_before_the_answer() {
    let mut session = Session::new();
    let all = (10..90).map(|number| file(&number.to_string(), 1, 0)).collect();
    show(&mut session, "/home/work", all);
    session.editor.screen(20, 60);
    session.press("D");
    plan(&mut session, Ok(vec![delete("10")]));
    session.press("C-v C-n");
    assert!(session.editor.prompt().is_some());
    assert!(!lines(&mut session)[0].contains(HOME.trim_end_matches('/')));
}

#[test]
fn no_letter_counts_before_the_plan_is_there() {
    let mut session = listing();
    session.press("n D y");
    assert!(!session.calls.iter().any(|request| matches!(request.call, Call::Work { .. })));
    plan(&mut session, Ok(vec![delete("a.rs")]));
    assert!(session.editor.prompt().is_some());
    session.press("n D C-g");
    plan(&mut session, Ok(vec![delete("a.rs")]));
    assert!(session.editor.prompt().is_none(), "the user has stopped it");
    assert!(lines(&mut session)[2].contains("700"));
}

#[test]
fn a_reason_against_a_work_is_shown() {
    let mut session = listing();
    session.press("n D");
    plan(&mut session, Err("There is no recycle bin for /home/work"));
    assert!(session.editor.prompt().is_none());
    assert_eq!(session.editor.message(), "There is no recycle bin for /home/work");
}

#[test]
fn flagged_files_are_deleted_together() {
    let mut session = listing();
    session.press("x");
    assert_eq!(session.editor.message(), "No file is flagged for deletion");
    session.press("m d p d x");
    let steps = vec![delete("a.rs")];
    let work = plan(&mut session, Ok(steps));
    assert_eq!(work, Work::Delete { paths: paths(&["a.rs"]) });
}

#[test]
fn a_new_name_takes_the_cursor_and_the_open_file_along() {
    let mut session = listing();
    session.press("n RET");
    let opened = |file, name: &str| Answer::Opened {
        file: FileId(file),
        path: path(name),
        text: "one\ntwo\n".into(),
    };
    session.answer(Ok(opened(4, "a.rs")));
    session.press("C-n X C-x b RET R");
    assert_eq!(bottom(&mut session), "Move a.rs to: ");
    session.write("z.rs");
    session.press("RET");
    let work = plan(&mut session, Ok(vec![moved("a.rs", "z.rs")]));
    assert_eq!(work, Work::Move { paths: paths(&["a.rs"]), to: path("z.rs") });
    session.press("y");
    finish(&mut session, Ok(worked(0)));
    assert_eq!(session.editor.message(), "Moved a.rs");
    renew(&mut session, &["b9.rs", "b10.rs", "z.rs"]);
    assert_eq!(here(&session), "z.rs");

    // The file opens again at its new place, with the text that is not saved.
    let reopen = Call::Reopen { file: FileId(4), path: path("z.rs") };
    let open = session.last(|call| *call == reopen);
    session.reply(open, Ok(opened(5, "z.rs")));
    let calls: Vec<_> = session.calls.iter().rev().take(2).map(|call| call.call.clone()).collect();
    assert!(calls.contains(&Call::Close { file: FileId(4) }), "{calls:?}");
    let edit = calls.iter().find_map(|call| match call {
        Call::Edit { file: FileId(5), change } => Some(change),
        _ => None,
    });
    let mut text = text_editor_text::Text::from("one\ntwo\n");
    edit.unwrap().apply(&mut text).unwrap();
    assert_eq!(text.to_string(), "one\nXtwo\n");
    assert_eq!(here(&session), "z.rs", "the listing still shows");
    session.press("C-x b RET");
    assert_eq!(session.editor.name(), "z.rs");
    assert_eq!(session.text(), "one\nXtwo\n");
    assert!(session.editor.is_modified());
    session.press("C-/");
    assert_eq!(session.text(), "one\ntwo\n");
    assert!(!session.editor.is_modified());
}

#[test]
fn a_new_folder_is_made_at_once() {
    let mut session = listing();
    session.press("+");
    assert_eq!(bottom(&mut session), "Create folder: ");
    session.write("new");
    session.press("RET");
    let step = Step::MakeFolder { path: path("new") };
    let work = plan(&mut session, Ok(vec![step.clone()]));
    assert_eq!(work, Work::MakeFolder { path: path("new") });
    assert_eq!(finish(&mut session, Ok(worked(0))), [step]);
    assert_eq!(session.editor.message(), "Created new");
    renew(&mut session, &["a", "new"]);
    assert_eq!(here(&session), "new");
}

/// Deletes the file at the cursor.
fn delete_here(session: &mut Session, name: &str, work: u64) {
    session.press("D");
    plan(session, Ok(vec![delete(name)]));
    session.press("y");
    finish(session, Ok(worked(work)));
}

fn undone(session: &Session) -> u64 {
    match session.calls.last().unwrap().call {
        Call::TakeBack { work } => work,
        ref other => panic!("{other:?}"),
    }
}

#[test]
fn an_undo_brings_deleted_files_back() {
    let mut session = listing();
    session.press("n");
    delete_here(&mut session, "a.rs", 7);
    assert_eq!(session.editor.message(), "Moved a.rs to the recycle bin");
    renew(&mut session, &["b9.rs"]);
    session.press("m C-/");
    assert_eq!(marks(&mut session), " ", "a mark goes first");
    session.press("C-/");
    assert_eq!(undone(&session), 7);
    session.answer(Ok(Answer::Done));
    assert_eq!(session.editor.message(), "Undid the deletion of a.rs");
    renew(&mut session, &["a.rs", "b9.rs"]);
    assert_eq!(here(&session), "a.rs");
    session.press("C-/");
    assert_eq!(session.editor.message(), "Nothing to undo");
}

#[test]
fn an_undo_that_fails_can_be_tried_again() {
    let mut session = listing();
    session.press("n");
    delete_here(&mut session, "a.rs", 7);
    session.press("C-/");
    session.answer(Err(Problem::System("a.rs already exists".into())));
    assert_eq!(session.editor.message(), "a.rs already exists");
    session.press("C-/");
    assert_eq!(undone(&session), 7);
}

#[test]
fn older_work_is_undone_only_after_a_yes() {
    let mut session = listing();
    session.press("n");
    delete_here(&mut session, "a.rs", 0);
    session.press("n");
    delete_here(&mut session, "b9.rs", 1);
    session.press("C-/");
    assert_eq!(undone(&session), 1);
    session.answer(Ok(Answer::Done));
    session.press("C-/");
    let question = "Undo the deletion of a.rs in /home/work? (y/n) ";
    assert_eq!(bottom(&mut session), question);
    session.press("n");
    assert_eq!(session.editor.prompt(), None);
    session.press("C-/ y");
    assert_eq!(undone(&session), 0);
}

#[test]
fn work_of_another_listing_is_undone_only_after_a_yes() {
    let mut session = listing();
    session.press("n");
    delete_here(&mut session, "a.rs", 0);
    show(&mut session, "/tmp", vec![folder("x")]);
    session.press("C-/");
    let question = "Undo the deletion of a.rs in /home/work? (y/n) ";
    assert_eq!(bottom(&mut session), question);
    session.press("y");
    assert_eq!(undone(&session), 0);
}

#[test]
fn a_part_of_a_work_is_told_and_can_be_undone() {
    let mut session = listing();
    session.press("n m m C");
    session.write("src");
    session.press("RET");
    plan(&mut session, Ok(vec![copy("a.rs", "src/a.rs"), copy("b9.rs", "src/b9.rs")]));
    session.press("y");
    let problem = Some("b9.rs: No space left".to_owned());
    finish(&mut session, Ok(Answer::Worked { work: 3, problem }));
    assert_eq!(session.editor.message(), "Only partly done. b9.rs: No space left");
    session.press("C-/");
    assert_eq!(undone(&session), 3);
}

#[test]
fn the_editor_asks_before_it_quits_during_a_copy() {
    let mut session = listing();
    session.press("n C b RET");
    plan(&mut session, Ok(vec![copy("a.rs", "b")]));
    session.press("y C-x C-c");
    assert_eq!(bottom(&mut session), "A file operation is still running. Quit anyway? (y/n) ");
    session.press("n");
    finish(&mut session, Ok(worked(0)));
    session.press("C-x C-c");
    assert!(session.effects.contains(&Effect::Quit));
}

/// Starts the change of names and gives the first two files new ones.
fn rename() -> Session {
    let mut session = listing();
    session.press("n C-x C-q");
    session.write("x");
    session.press("C-n C-a");
    session.write("y");
    session
}

#[test]
fn new_names_are_not_lost_without_a_question() {
    let mut session = rename();
    session.press("C-x C-c");
    assert_eq!(bottom(&mut session), "The new names in work are not used. Quit anyway? (y/n) ");
    session.press("n C-x k");
    let question = "The new names in work are not used. Discard them (d) or cancel (n)? ";
    assert_eq!(bottom(&mut session), question);
    session.press("n");
    assert_eq!(names(&mut session)[1], "xa.rs");
    session.press("C-x s");
    assert_eq!(session.editor.message(), "The new names in work are not used");
    session.press("C-c C-k C-x C-c");
    assert_eq!(session.effects, [Effect::Quit]);
}

/// The recycle bin has the file.
#[test]
fn a_file_from_the_own_deletion_closes_without_a_question() {
    for is_early in [true, false] {
        let mut session = listing();
        session.press("n");
        session.open(FileId(5), "/home/work/a.rs", "text");
        session.press("C-x b RET");
        assert_eq!(here(&session), "a.rs");
        let gone = Event::DiskChanged { file: FileId(5), is_gone: true };
        session.press("D");
        plan(&mut session, Ok(vec![delete("a.rs")]));
        session.press("y");
        if is_early {
            session.editor.hear(gone.clone());
        }
        finish(&mut session, Ok(worked(0)));
        if !is_early {
            session.editor.hear(gone);
        }
        session.press("C-x C-c");
        assert!(session.effects.contains(&Effect::Quit), "{is_early}");
    }
}

#[test]
fn names_change_as_text() {
    let mut session = listing();
    session.press("n C-x C-q");
    assert_eq!(session.editor.message(), "C-c C-c shows the renames, C-c C-k cancels");
    let mode = session.editor.screen(20, 60).mode.to_string();
    assert_eq!(mode, "U:---  work  All  (Editable Dired)");
    session.write("x");
    session.press("RET");
    assert_eq!(names(&mut session), ["src", "xa.rs", "b9.rs", "b10.rs"]);
    assert_eq!(here(&session), "b9.rs", "RET goes to the next name");
    session.press("S-TAB");
    assert_eq!(here(&session), "xa.rs", "shift and TAB go back");
    session.press("TAB");
    let mode = session.editor.screen(20, 60).mode.to_string();
    assert_eq!(mode, "U:**-  work  All  (Editable Dired)");
    let row = &session.editor.screen(20, 60).rows[2];
    assert_eq!((row.pieces[0].text.as_str(), row.pieces[0].tone), ("xa.rs", Tone::Changed));
    session.press("M-<");
    session.write("x");
    assert!(session.text().starts_with("/home/work:\n"), "the path is no name");
    session.press("C-/");
    assert_eq!(names(&mut session), ["src", "a.rs", "b9.rs", "b10.rs"]);
}

#[test]
fn a_line_break_in_a_name_is_kept_and_can_be_deleted() {
    let old = "a\\n\nb";
    let new = |keys: &str| {
        let mut session = Session::new();
        show(&mut session, "/w", vec![file(old, 1, 0)]);
        assert_eq!(session.text(), "/w:\na\\\\n\\nb");
        session.press(keys);
        session.press("C-c C-c");
        let plan = session.calls.iter().rev().find_map(|request| match &request.call {
            Call::Plan { work: Work::Rename { names } } => Some(names.clone()),
            _ => None,
        });
        let [(path, name)] = plan.unwrap().try_into().unwrap();
        assert_eq!(path, format!("/w/{old}"));
        name
    };
    assert_eq!(new("C-x C-q C-e c"), "a\\n\nbc");
    assert_eq!(new("C-x C-q C-e C-b DEL DEL"), "a\\nb");
}

#[test]
fn new_names_are_shown_first_and_given_after_a_second_time() {
    let mut session = rename();
    session.press("C-c C-c");
    let steps = vec![moved("a.rs", "xa.rs"), moved("b9.rs", "yb9.rs")];
    let work = plan(&mut session, Ok(steps.clone()));
    let new = |old, new: &str| (path(old), new.to_owned());
    assert_eq!(work, Work::Rename { names: vec![new("a.rs", "xa.rs"), new("b9.rs", "yb9.rs")] });
    assert_eq!(session.editor.message(), "C-c C-c renames 2 files, C-c C-k cancels");
    let shown = lines(&mut session);
    assert_eq!(shown[2], "  a.rs    \u{2192} xa.rs");
    assert_eq!(shown[3], "  b9.rs   \u{2192} yb9.rs");
    assert!(shown[1].contains("2001"));

    session.press("C-c C-c");
    assert_eq!(session.editor.message(), "Renaming 2 files");
    assert_eq!(finish(&mut session, Ok(worked(0))), steps);
    assert_eq!(session.editor.message(), "Renamed 2 files");
    assert_eq!(names(&mut session), ["src", "xa.rs", "yb9.rs", "b10.rs"]);
    renew(&mut session, &["b10.rs", "xa.rs", "yb9.rs"]);
    assert_eq!(here(&session), "yb9.rs");
    session.press("z");
    assert_eq!(session.editor.message(), "z is undefined here");
    session.press("C-/");
    assert_eq!(undone(&session), 0);
}

#[test]
fn a_change_after_the_look_at_new_names_needs_another_look() {
    let mut session = rename();
    session.press("C-c C-c");
    plan(&mut session, Ok(vec![moved("a.rs", "xa.rs"), moved("b9.rs", "yb9.rs")]));
    session.write("z");
    assert_eq!(lines(&mut session)[3].split_whitespace().next(), Some("yzb9.rs"));
    session.calls.clear();
    session.press("C-c C-c");
    assert!(matches!(session.calls.last().unwrap().call, Call::Plan { .. }));
    // An answer for names that have changed since is of no use.
    session.write("z");
    plan(&mut session, Ok(vec![moved("a.rs", "xa.rs")]));
    assert!(lines(&mut session)[2].contains("700"));
}

#[test]
fn names_that_stop_are_the_old_ones() {
    let mut session = rename();
    session.press("C-c C-k");
    assert_eq!(names(&mut session), ["src", "a.rs", "b9.rs", "b10.rs"]);
    session.press("z");
    assert_eq!(session.editor.message(), "z is undefined here");
    session.press("C-x C-q C-c C-c");
    assert_eq!(session.editor.message(), "No name has changed");
    session.press("z");
    assert_eq!(session.editor.message(), "z is undefined here");
}

#[test]
fn a_folder_that_is_read_again_keeps_the_names_that_change() {
    let mut session = listing();
    session.press("g n C-x C-q");
    session.write("x");
    renew(&mut session, &["other"]);
    assert_eq!(names(&mut session), ["src", "xa.rs", "b9.rs", "b10.rs"]);
    session.press("C-c C-c");
    plan(&mut session, Err("/home/work/xa.rs already exists"));
    assert_eq!(session.editor.message(), "/home/work/xa.rs already exists");
    assert_eq!(names(&mut session)[1], "xa.rs", "the user can write another name");
    session.press("C-c C-k");
    renew(&mut session, &["other"]);
    assert_eq!(names(&mut session), ["other"]);
}
