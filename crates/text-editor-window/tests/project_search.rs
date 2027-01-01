#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod session;

use std::time::Duration;

use proptest::prelude::*;
use session::{Session, line};
use text_editor_protocol::{Answer, Call, FileId, FoundFile, FoundPart, Problem};
use text_editor_window::{Effect, Number, Slot};

const LIB: &str = "mod a;\n\nfn main() {\n    let one = 1;\n    let one = one;\n}\n";
const NOTES: &str = "one\ntwo\nthree\nsomeone\n";

/// The matches of a search for `input` as the host finds them. Adjacent lines are one part.
fn found(input: &str, files: &[(&str, &str)]) -> Answer {
    let part = |text: &str, line: usize, start: usize| FoundPart {
        line,
        start,
        text: text.into(),
        matches: text.match_indices(input).map(|(at, _)| at..at + input.len()).collect(),
        is_piece: [false; 2],
    };
    let file = |(path, text): &(&str, &str)| {
        let mut parts: Vec<FoundPart> = Vec::new();
        let (mut start, mut last) = (0, None);
        for (number, own) in text.lines().enumerate() {
            if own.contains(input) {
                match parts.last_mut().filter(|_| last.is_some_and(|last| last + 1 == number)) {
                    Some(before) => {
                        *before =
                            part(&format!("{}\n{own}", before.text), before.line, before.start);
                    }
                    None => parts.push(part(own, number, start)),
                }
                last = Some(number);
            }
            start += own.len() + 1;
        }
        FoundFile { path: (*path).into(), parts }
    };
    let files = files.iter().map(file).filter(|file| !file.parts.is_empty()).collect();
    Answer::Found { root: "/work".into(), files, is_cut: false }
}

/// A session with one of two files of a project open, and with the prompt of the search.
fn session() -> Session {
    let mut session = Session::new();
    session.open(FileId(1), "/work/src/lib.rs", LIB);
    session.editor.set_size(30, 80);
    session.press("C-x p g");
    session
}

/// Searches for "one" in both files, with the results in their pane.
fn results() -> Session {
    let mut session = session();
    session.write("one");
    session.answer(Ok(found("one", &[("notes.txt", NOTES), ("src/lib.rs", LIB)])));
    session.press("RET");
    session
}

/// Searches for `input` in a project with one file, which is open and has this text.
fn results_of(input: &str, text: &str) -> Session {
    let mut session = Session::new();
    session.open(FileId(1), "/work/src/lib.rs", text);
    session.editor.set_size(30, 80);
    session.press("C-x p g");
    session.write(input);
    session.answer(Ok(found(input, &[("src/lib.rs", text)])));
    session.press("RET");
    session
}

fn searches(session: &Session) -> Vec<(String, String, bool, bool)> {
    let own = |call: &Call| match call {
        Call::Search { folder, input, is_regex, all } => {
            Some((folder.clone(), input.clone(), *is_regex, *all))
        }
        _ => None,
    };
    session.calls.iter().filter_map(|request| own(&request.call)).collect()
}

/// The rows of the current pane, each with its number.
fn rows(session: &mut Session) -> Vec<String> {
    rows_in(session, 30)
}

/// The rows of the current pane in a window with this height.
fn rows_in(session: &mut Session, height: usize) -> Vec<String> {
    let screen = session.editor.screen(height, 80);
    let row = |row: &text_editor_window::Row| match row.number {
        Number::Line => format!("line {} {}", row.line, line(row)),
        Number::Other(number) => format!("{number} {}", line(row)),
        Number::Hidden => line(row),
    };
    screen.rows.iter().map(row).collect()
}

fn note(session: &mut Session) -> String {
    session.editor.screen(30, 80).note
}

/// The host opens the file with the notes.
fn open_notes(session: &mut Session, text: &str) {
    let file =
        Answer::Opened { file: FileId(2), path: "/work/notes.txt".into(), text: text.into() };
    session.reply(session.last(|call| matches!(call, Call::Open { .. })), Ok(file));
}

/// The number of panes in the window.
fn panes(session: &mut Session) -> usize {
    session.editor.screen(30, 80).others.len() + 1
}

fn name(session: &mut Session) -> String {
    session.editor.screen(30, 80).mode.name
}

/// The text of the file in the other pane.
fn other(session: &mut Session) -> String {
    session.press("C-x o");
    let text = session.text();
    session.press("C-x o");
    text
}

fn edits(session: &Session) -> usize {
    session.calls.iter().filter(|request| matches!(request.call, Call::Edit { .. })).count()
}

#[test]
fn the_results_are_in_a_pane_below_the_file() {
    let mut session = session();
    session.write("one");
    let search = |input: &str| ("/work/src".to_owned(), input.to_owned(), false, false);
    assert_eq!(searches(&session), [search("o"), search("on"), search("one")]);
    assert_eq!(panes(&mut session), 1);
    assert_eq!(note(&mut session), "Searching");
    session.answer(Ok(found("one", &[("notes.txt", NOTES), ("src/lib.rs", LIB)])));
    assert_eq!(panes(&mut session), 2);
    assert_eq!(name(&mut session), "*search*");
    let all = [
        "notes.txt",
        "1 one",
        "4 someone",
        "src/lib.rs",
        "4     let one = 1;",
        "5     let one = one;",
    ];
    assert_eq!(rows(&mut session), all);
    assert_eq!(note(&mut session), "1 of 5 in 2 files");
    session.press("C-s C-s");
    assert_eq!(note(&mut session), "3 of 5 in 2 files");
    session.press("C-r C-r C-r");
    assert_eq!(note(&mut session), "5 of 5 in 2 files");
    session.press("RET");
    assert!(session.editor.prompt().is_none());
    assert_eq!(name(&mut session), "*search*");
    // The cursor is at the last match.
    session.write("X");
    assert!(session.text().ends_with("let one = Xone;"));
}

#[test]
fn a_canceled_search_leaves_the_window_as_it_was() {
    let mut session = session();
    session.write("one");
    session.answer(Ok(found("one", &[("notes.txt", NOTES)])));
    assert_eq!(panes(&mut session), 2);
    session.press("C-g");
    assert_eq!((panes(&mut session), name(&mut session)), (1, "lib.rs".into()));

    // The earlier results come back, with their cursor and their changes.
    let mut session = results();
    session.press("C-e");
    session.write("!");
    open_notes(&mut session, NOTES);
    let before = session.text();
    session.press("C-x p g");
    session.write("mod");
    session.answer(Ok(found("mod", &[("src/lib.rs", LIB)])));
    assert_eq!(rows(&mut session), ["src/lib.rs", "1 mod a;"]);
    session.write("x");
    session.answer(Ok(found("modx", &[("src/lib.rs", LIB)])));
    assert_eq!(rows(&mut session), [""]);
    assert_eq!(note(&mut session), "No match");
    session.press("C-g");
    assert_eq!(session.text(), before);
    session.write("?");
    assert!(session.text().starts_with("notes.txt\none!?\n"));
}

#[test]
fn an_older_answer_is_not_shown() {
    let mut session = session();
    session.write("on");
    let first = session.last(|call| matches!(call, Call::Search { .. }));
    session.write("e");
    session.reply(first, Ok(found("on", &[("notes.txt", NOTES)])));
    assert_eq!(panes(&mut session), 1);
    session.reply(first, Err(Problem::Stopped));
    session.answer(Ok(found("one", &[("notes.txt", NOTES)])));
    assert_eq!(note(&mut session), "1 of 2 in 1 file");
}

#[test]
fn a_search_without_a_match_says_so() {
    let mut session = session();
    session.write("xyz");
    session.answer(Ok(found("xyz", &[("notes.txt", NOTES)])));
    assert_eq!((panes(&mut session), note(&mut session)), (1, "No match".into()));
    let hint = session.editor.screen(30, 80).hint.unwrap();
    assert_eq!(hint.about, "M-i adds the ignored files");
    session.press("M-i");
    let label = session.editor.prompt().unwrap().label.clone();
    assert_eq!(label, "Search in project (with ignored): ");
    assert!(searches(&session).last().unwrap().3);
    session.answer(Ok(found("xyz", &[("notes.txt", NOTES)])));
    assert_eq!(session.editor.screen(30, 80).hint, None);
    session.press("RET");
    assert!(session.editor.prompt().is_none());
    assert_eq!(session.editor.message(), "No match for xyz");

    // A regular expression with an error is not sent.
    session.press("C-x p g M-r");
    session.write("(");
    assert_eq!(session.editor.prompt().unwrap().label, "Regex search in project: ");
    let count = searches(&session).len();
    session.press("M-r");
    assert_eq!(searches(&session).len(), count + 1);
}

#[test]
fn return_waits_for_the_results() {
    let mut session = session();
    session.write("one");
    session.press("RET");
    assert!(session.editor.prompt().is_some());
    session.answer(Ok(found("one", &[("notes.txt", NOTES)])));
    assert!(session.editor.prompt().is_none());
    assert_eq!(name(&mut session), "*search*");
}

#[test]
fn an_edit_in_the_results_changes_an_open_file() {
    let mut session = results();
    session.press("M-> C-b");
    session.calls.clear();
    session.write("ab");
    assert!(session.text().ends_with("let one = oneab;"));
    assert_eq!(edits(&session), 2);
    let text = LIB.replace("= one;", "= oneab;");
    assert_eq!(other(&mut session), text);
    // One undo takes the typed letters back in both places, from either side.
    session.press("C-/");
    assert!(session.text().ends_with("let one = one;"));
    assert_eq!(other(&mut session), LIB);
    session.press("C-S-z");
    assert_eq!(other(&mut session), text);
    session.press("C-x o C-/ C-x o");
    assert!(session.text().ends_with("let one = one;"));
    assert_eq!(other(&mut session), LIB);
}

#[test]
fn an_edit_in_a_file_changes_the_results() {
    let mut session = results();
    session.press("C-x o M-<");
    session.write("// ");
    session.press("RET C-x o");
    let all = rows(&mut session);
    assert_eq!(all[4..], ["5     let one = 1;", "6     let one = one;"]);
    session.press("C-x o C-n C-n C-n C-e");
    session.write(" // here");
    session.press("C-x o");
    assert_eq!(rows(&mut session)[4], "5     let one = 1; // here");
    session.press("C-x o C-/ C-x o");
    assert_eq!(rows(&mut session)[4], "5     let one = 1; // ");
}

#[test]
fn the_paths_and_the_borders_of_the_lines_do_not_change() {
    let mut session = results();
    let before = session.text();
    session.press("M-<");
    session.write("x");
    assert_eq!(session.text(), before);
    // The line break after a line belongs to the results.
    session.press("C-n C-e C-d");
    assert_eq!(session.text(), before);
    session.press("C-a DEL");
    assert_eq!(session.text(), before);
}

#[test]
fn the_host_opens_a_file_for_an_edit() {
    let mut session = results();
    session.press("M-< C-n");
    session.calls.clear();
    session.write("X");
    let opens = |session: &Session| {
        session.calls.iter().filter(|request| matches!(request.call, Call::Open { .. })).count()
    };
    assert_eq!(opens(&session), 1);
    // The next letters do not wait for the host, and go to the file with the first one.
    session.write("YZ");
    assert_eq!(opens(&session), 1);
    assert_eq!(session.text().lines().nth(1), Some("XYZone"));
    session.press("C-x p g");
    assert!(session.editor.prompt().is_none());
    assert_eq!(session.editor.message(), "The files with the last changes are still opening");
    let opened =
        Answer::Opened { file: FileId(2), path: "/work/notes.txt".into(), text: NOTES.into() };
    session.reply(session.last(|call| matches!(call, Call::Open { .. })), Ok(opened));
    assert!(session.text().starts_with("notes.txt\nXYZone\n"));
    assert_eq!(name(&mut session), "*search*");
    session.press("C-x b");
    session.write("notes.txt");
    session.press("RET");
    assert_eq!(session.text(), format!("XYZ{NOTES}"));
    assert!(session.editor.is_modified());
    session.press("C-/ C-x o C-x o");
    assert_eq!(session.text(), NOTES);
}

#[test]
fn an_undo_in_a_file_goes_to_the_change_from_the_results() {
    let mut session = results();
    session.press("M-< C-n C-n");
    session.write("X");
    open_notes(&mut session, NOTES);
    session.press("C-x o C-x b");
    session.write("notes.txt");
    session.press("RET M-< C-/");
    assert_eq!(session.text(), NOTES);
    let document = session.editor.document();
    assert_eq!(document.text().place(document.selections().cursor()).line, 3);
}

#[test]
fn the_paths_do_not_scroll_to_the_side() {
    let mut session = session();
    session.write("one");
    let long = format!("one{}", " two".repeat(40));
    session.answer(Ok(found("one", &[("notes.txt", &long)])));
    session.press("RET C-e");
    let all = rows(&mut session);
    assert_eq!(all[0], "notes.txt");
    assert!(all[1].starts_with("1 ") && all[1].ends_with(" two"), "{all:?}");
    assert!(!all[1].contains("one"));
}

#[test]
fn a_file_opened_with_return_has_the_changes_from_the_results() {
    let mut session = results();
    session.press("M-< C-n");
    session.write("X");
    let first = session.last(|call| matches!(call, Call::Open { .. }));
    session.press("RET");
    // The file for the visible pane opens first.
    open_notes(&mut session, NOTES);
    assert_eq!((name(&mut session), session.text()), ("notes.txt".into(), format!("X{NOTES}")));
    session.write("Y");
    session.reply(first, Err(Problem::System("Too many files".into())));
    assert_eq!(session.text(), format!("XY{NOTES}"));
    session.press("C-x o");
    assert_eq!(session.text().lines().nth(1), Some("XYone"));
}

#[test]
fn a_file_that_has_changed_since_the_search_refuses_an_edit() {
    let mut session = results();
    let before = session.text();
    session.press("M-< C-n");
    session.write("X");
    let opened = |text: &str| Answer::Opened {
        file: FileId(2),
        path: "/work/notes.txt".into(),
        text: text.into(),
    };
    let open = session.last(|call| matches!(call, Call::Open { .. }));
    session.reply(open, Ok(opened("zero\none\n")));
    assert_eq!(session.text(), before);
    assert_eq!(session.editor.message(), "notes.txt has changed since the search");
    session.last(|call| matches!(call, Call::Close { file: FileId(2) }));

    // The host opens a deleted file as a new one.
    session.write("X");
    let open = session.last(|call| matches!(call, Call::Open { .. }));
    session.reply(open, Ok(opened("")));
    assert_eq!(session.text(), before);
    assert_eq!(session.editor.message(), "notes.txt is empty or no longer exists");
    session.press("C-x b");
    assert!(session.editor.screen(20, 60).list.is_none(), "no other file is open");

    let mut session = results();
    session.press("M-< C-n");
    session.write("X");
    let open = session.last(|call| matches!(call, Call::Open { .. }));
    session.reply(open, Err(Problem::System("Permission denied".into())));
    assert_eq!(session.text(), before);
    assert_ne!(session.editor.message(), "");
}

#[test]
fn return_opens_the_line_in_the_file() {
    let mut session = results();
    session.press("M-> RET");
    assert_eq!(name(&mut session), "lib.rs");
    assert_eq!(panes(&mut session), 2);
    let document = session.editor.document();
    assert_eq!(document.text().place(document.selections().cursor()).line, 4);

    session.press("C-x o M-< C-n C-n RET");
    let opened =
        Answer::Opened { file: FileId(2), path: "/work/notes.txt".into(), text: NOTES.into() };
    session.answer(Ok(opened));
    assert_eq!(name(&mut session), "notes.txt");
    let document = session.editor.document();
    assert_eq!(document.text().place(document.selections().cursor()).line, 3);
    let screen = session.editor.screen(30, 80);
    assert!(screen.layout.find(Slot::File(screen.others[0].pane)).is_some());
    assert_eq!(screen.others[0].mode.name, "*search*");
}

#[test]
fn incomplete_results_are_told() {
    let mut session = session();
    session.write("one");
    let mut answer = found("one", &[("src/lib.rs", LIB)]);
    if let Answer::Found { is_cut, .. } = &mut answer {
        *is_cut = true;
    }
    session.answer(Ok(answer.clone()));
    session.press("RET");
    assert_eq!(session.editor.message(), "*search* has only the first matches");
    session.press("C-x p r");
    session.write("one");
    session.answer(Ok(answer));
    session.press("RET");
    session.write("two");
    assert_eq!(note(&mut session), "1 of 3+");
    session.press("C-RET");
    let message = "Replaced 3 matches in one file. The project has more";
    assert_eq!(session.editor.message(), message);
}

/// The label and the input of the prompt.
fn bottom(session: &mut Session) -> String {
    session.editor.screen(30, 80).bottom
}

/// The text of the results from [`results`].
const RESULTS: &str = "notes.txt\none\nsomeone\nsrc/lib.rs\n    let one = 1;\n    let one = one;";

/// Returns the texts of the rows in the results, with the new text of each match in brackets.
fn new_texts(session: &mut Session) -> Vec<String> {
    let rows = session.editor.screen(30, 80).rows;
    let texts = rows.iter().map(|row| {
        let mut parts: Vec<_> =
            row.parts.iter().map(|part| (part.cell, part.text.clone())).collect();
        parts.extend(row.pieces.iter().map(|piece| (piece.cell, piece.text.clone())));
        parts.extend(row.added.iter().map(|part| (part.cell, format!("[{}]", part.text))));
        parts.sort();
        parts.into_iter().map(|(_, text)| text).collect::<String>()
    });
    texts.collect()
}

#[test]
fn a_replacement_in_the_project_shows_all_changes_first() {
    let mut session = session();
    session.press("C-g C-x p r");
    assert_eq!(bottom(&mut session), "Replace in project: ");
    session.write("one");
    session.answer(Ok(found("one", &[("notes.txt", NOTES), ("src/lib.rs", LIB)])));
    session.press("RET");
    session.write("two");
    assert_eq!(bottom(&mut session), "Replace one with: two");
    assert_eq!(note(&mut session), "1 of 5");
    assert_eq!(session.text(), RESULTS);
    let new = new_texts(&mut session);
    assert_eq!(new[1], "one[two]");
    assert_eq!(new.last().unwrap(), "    let one[two] = one[two];");
    // One match of the file that is open stays as it is.
    session.press("C-s M-k C-RET");
    assert_eq!(session.editor.message(), "Replaced 4 matches in 2 files");
    assert!(session.text().contains("    let two = 1;\n    let two = two;"));
    let opens = session.calls.iter().filter(|request| matches!(request.call, Call::Open { .. }));
    assert_eq!(opens.count(), 1);
    open_notes(&mut session, NOTES);
    session.press("C-/");
    assert_eq!(session.text(), RESULTS);
    assert!(!session.editor.is_modified());
}

#[test]
fn keys_after_return_wait_for_the_results() {
    let answer = |files| Ok(found("one", files));
    let mut session = session();
    session.press("C-g C-x p r");
    session.write("one");
    session.press("RET");
    session.write("two");
    session.press("C-RET");
    assert_eq!(
        (session.text(), bottom(&mut session)),
        (LIB.into(), "Replace in project: one".into())
    );
    session.answer(answer(&[("src/lib.rs", LIB)]));
    assert_eq!(session.editor.message(), "Replaced 3 matches in one file");
    // Without a match, the keys do not go to the file.
    session.press("C-/ C-x 0 C-x p r");
    session.write("one");
    session.press("RET");
    session.write("two");
    session.answer(answer(&[]));
    assert_eq!(bottom(&mut session), "Replace in project: one");
    assert_eq!(note(&mut session), "No match");
    session.press("C-g C-x p g");
    session.write("one");
    session.press("RET");
    session.write("two");
    session.answer(answer(&[]));
    assert!(session.editor.prompt().is_none());
    assert_eq!(session.text(), LIB);
    // C-g does not wait.
    session.press("C-x p g");
    session.write("one");
    session.press("RET C-g");
    assert!(session.editor.prompt().is_none());
}

#[test]
fn a_canceled_replacement_in_the_project_closes_the_results() {
    let mut session = session();
    session.press("C-g C-x p r");
    session.write("one");
    session.press("RET");
    session.answer(Ok(found("one", &[("src/lib.rs", LIB)])));
    assert_eq!((panes(&mut session), bottom(&mut session).as_str()), (2, "Replace one with: "));
    session.press("C-g");
    assert_eq!((panes(&mut session), session.text()), (1, LIB.into()));
    // After a change, the results stay.
    session.press("C-x p r");
    session.write("one");
    session.answer(Ok(found("one", &[("src/lib.rs", LIB)])));
    session.press("RET");
    session.write("two");
    session.press("RET C-g");
    assert_eq!((panes(&mut session), name(&mut session)), (2, "*search*".into()));
    assert_eq!(session.editor.message(), "Replaced one match in one file");
}

#[test]
fn a_search_in_the_project_continues_as_a_replacement() {
    let mut session = session();
    session.press("C-g C-x p g M-%");
    assert_eq!(bottom(&mut session), "Replace in project: ");
    session.press("C-g C-x p g M-r");
    // The match ends before the path of the next file.
    session.write("one[^x]*");
    session.answer(Ok(found("one", &[("notes.txt", "one"), ("src/lib.rs", LIB)])));
    session.press("M-%");
    session.write("-");
    assert_eq!(new_texts(&mut session)[..3], ["notes.txt", "one[-]", "src/lib.rs"]);
}

#[test]
fn a_save_in_the_results_saves_their_files() {
    let mut session = results();
    session.press("M->");
    session.write("x");
    session.calls.clear();
    session.press("C-x C-s");
    // Before the save, the file is formatted.
    let saves = |call: &Call| matches!(call, Call::Format { file: FileId(1), .. });
    assert_eq!(session.calls.iter().filter(|request| saves(&request.call)).count(), 1);
}

#[test]
fn a_save_in_the_results_waits_for_files_that_open() {
    let opened = |file, name: &str, text: &str| {
        Ok(Answer::Opened { file: FileId(file), path: format!("/work/{name}"), text: text.into() })
    };
    let mut session = session();
    session.press("C-g C-x p r");
    session.write("one");
    let files = [("a.txt", "one"), ("b.txt", "one"), ("c.txt", "one"), ("src/lib.rs", LIB)];
    session.answer(Ok(found("one", &files)));
    session.press("RET");
    session.write("two");
    session.press("C-RET C-x C-s");
    assert_eq!(session.editor.message(), "Saving after all files are open");
    let ids = |session: &Session, is_wanted: fn(&Call) -> bool| -> Vec<u64> {
        let calls = session.calls.iter().filter(|request| is_wanted(&request.call));
        calls.map(|request| request.id).collect()
    };
    let formats = |call: &Call| matches!(call, Call::Format { .. });
    let opens = ids(&session, |call| matches!(call, Call::Open { .. }));
    assert_eq!(opens.len(), 3);
    session.reply(opens[0], opened(2, "a.txt", "one"));
    // This file has changed since the search.
    session.reply(opens[1], opened(3, "b.txt", "a one"));
    assert_eq!(session.editor.message(), "b.txt has changed since the search");
    assert_eq!(ids(&session, formats).len(), 0);
    session.reply(opens[2], opened(4, "c.txt", "one"));
    let formats = ids(&session, formats);
    assert_eq!(formats.len(), 3);
    for id in formats {
        assert_eq!(session.editor.message(), "Saving 3 files");
        session.reply(id, Ok(Answer::Done));
        let save = session.last(|call| matches!(call, Call::Save { .. }));
        session.reply(save, Ok(Answer::Done));
    }
    let message = "Saved 3 of 4 files. b.txt has changed since the search";
    assert_eq!(session.editor.message(), message);
}

/// The highlighted parts of the rows in the current pane.
fn marks(session: &mut Session) -> Vec<String> {
    let screen = session.editor.screen(30, 80);
    let marked = |row: &text_editor_window::Row| -> Vec<String> {
        let text: Vec<char> = line(row).chars().collect();
        row.found.iter().map(|found| text[found.cells.clone()].iter().collect()).collect()
    };
    screen.rows.iter().flat_map(marked).collect()
}

#[test]
fn a_refused_replacement_keeps_the_marks_of_the_matches() {
    let mut session = session();
    session.press("C-g C-x p r");
    session.write("one");
    let notes = "one\none\n\na one b\none one\n";
    session.answer(Ok(found("one", &[("notes.txt", notes), ("src/lib.rs", LIB)])));
    session.press("RET");
    session.write("two");
    session.press("C-RET");
    assert_eq!(marks(&mut session), ["two"; 8]);
    open_notes(&mut session, "changed\n");
    assert_eq!(
        session.editor.message().split(". ").last(),
        Some("notes.txt has changed since the search")
    );
    assert_eq!(marks(&mut session), [["one"; 5].as_slice(), &["two"; 3]].concat());
    session.press("C-/");
    assert_eq!(marks(&mut session), ["one"; 8]);
}

#[test]
fn a_replacement_in_the_file_keeps_the_marks_of_the_matches() {
    let mut session = results_of("one", "one one\n\na one b one c\none\n\nx\n\none one\n");
    assert_eq!(marks(&mut session), ["one"; 7]);
    session.press("C-x o M-< M-%");
    session.write("one");
    session.press("RET");
    session.write("two");
    session.press("C-RET C-x o");
    assert_eq!(marks(&mut session), ["two"; 7]);
    session.press("C-x o C-/ C-x o");
    assert_eq!(marks(&mut session), ["one"; 7]);
}

#[test]
fn a_replacement_tells_which_file_did_not_change() {
    let mut session = session();
    session.press("C-g");
    session.open(FileId(2), "/work/notes.txt", "one more");
    session.press("C-x p r");
    session.write("one");
    session.answer(Ok(found("one", &[("notes.txt", NOTES), ("src/lib.rs", LIB)])));
    session.press("RET");
    session.write("two");
    session.press("C-RET");
    let message = "Replaced 3 matches in one file. notes.txt has changed since the search";
    assert_eq!(session.editor.message(), message);
    assert!(session.text().starts_with("notes.txt\none\nsomeone\n"));
}

#[test]
fn the_results_can_be_read_again() {
    let mut session = results();
    session.press("C-n");
    session.press("M-x");
    session.write("revert-file");
    session.press("RET");
    assert_eq!(searches(&session).len(), 4);
    session.answer(Ok(found("one", &[("notes.txt", "one\none\none\n")])));
    assert_eq!(rows(&mut session), ["notes.txt", "1 one", "2 one", "3 one"]);
    assert_eq!(session.editor.message(), "3 matches");
}

/// A window with the open file above the results, and a host that opens the notes.
struct Window {
    session: Session,
}

impl Window {
    /// Works in the pane of the open file.
    fn above<T>(&mut self, work: impl FnOnce(&mut Session) -> T) -> T {
        self.session.press("C-x o");
        let result = work(&mut self.session);
        self.session.press("C-x o");
        result
    }

    fn text_of(&mut self, name: &str) -> String {
        self.above(|session| {
            session.press("C-x b");
            session.write(name);
            session.press("RET");
            let text = session.text();
            session.press("C-x b");
            session.write("lib.rs");
            session.press("RET");
            text
        })
    }

    fn answer_opens(&mut self) {
        let calls = std::mem::take(&mut self.session.calls);
        for request in calls {
            if matches!(request.call, Call::Open { .. }) {
                self.session.calls.push(request);
                open_notes(&mut self.session, NOTES);
                self.session.calls.clear();
            }
        }
    }

    /// Whether each line of the results is the line of the file with its number, and each one that the file
    /// no longer has is empty.
    fn fits(&mut self) -> Result<(), TestCaseError> {
        let has_notes = self.has_notes();
        let notes = if has_notes { self.text_of("notes.txt") } else { NOTES.to_owned() };
        let files = [notes, self.text_of("lib.rs")];
        let mut file = 0;
        self.session.editor.scroll(-1000);
        let screen = self.session.editor.screen(1000, 1000);
        for row in &screen.rows {
            let text = line(row);
            if let Number::Other(number) = row.number {
                prop_assert_eq!(files[file].split('\n').nth(number - 1), Some(text.as_str()));
            } else if !text.is_empty() {
                file = usize::from(text == "src/lib.rs");
                prop_assert_eq!(text, ["notes.txt", "src/lib.rs"][file]);
            }
        }
        Ok(())
    }

    fn has_notes(&mut self) -> bool {
        self.above(|session| {
            session.press("C-x b");
            session.write("notes.tx");
            let has_notes = session.editor.screen(30, 80).hint.is_some_and(|hint| hint.count > 0);
            session.press("C-g");
            has_notes
        })
    }
}

#[test]
fn a_line_that_the_file_no_longer_has_cannot_be_changed() {
    let text = "apple\nfour\nfive\napple\n";
    let mut session = results_of("apple", text);
    session.press("C-x o M-< C-k C-k C-x o");
    assert_eq!(rows(&mut session), ["src/lib.rs", "", "3 apple"]);
    session.press("M-< C-n");
    session.write("X");
    assert_eq!(session.editor.message(), "The file no longer has this line");
    assert_eq!(rows(&mut session), ["src/lib.rs", "", "3 apple"]);
    assert_eq!(other(&mut session), "four\nfive\napple\n");
    session.press("RET");
    assert_eq!(session.editor.message(), "The file no longer has this line");
    // Only the file itself can bring the line back.
    session.press("C-/");
    let message = "lib.rs has changed since that edit. Undo it there";
    assert_eq!(session.editor.message(), message);
    assert_eq!(rows(&mut session), ["src/lib.rs", "", "3 apple"]);
    session.press("C-x o C-/ C-/ C-x o");
    assert_eq!(rows(&mut session), ["src/lib.rs", "1 apple", "4 apple"]);
    assert_eq!(other(&mut session), text);
}

/// The signs for the cut ends of each row.
fn signs(session: &mut Session) -> Vec<[bool; 2]> {
    let rows = session.editor.screen(20, 80).rows;
    rows.iter().map(|row| row.fringe.is_cut).collect()
}

#[test]
fn a_piece_of_a_long_line_has_a_sign_at_both_ends() {
    let mut session = session();
    session.press("C-x p g");
    session.write("one");
    let Answer::Found { root, mut files, is_cut } = found("one", &[("notes.txt", NOTES)]) else {
        unreachable!();
    };
    files[0].parts[0].is_piece = [true, true];
    session.answer(Ok(Answer::Found { root, files, is_cut }));
    session.press("RET");
    assert_eq!(signs(&mut session), [[false; 2], [true; 2], [false; 2]]);
}

/// The host sends the text of the file without the first edit in the results.
#[test]
fn a_complete_line_has_no_sign_after_an_edit_opens_its_file() {
    let mut session = results();
    session.press("M-< C-n");
    session.write("more than ");
    open_notes(&mut session, NOTES);
    assert_eq!(rows(&mut session)[..3], ["notes.txt", "1 more than one", "4 someone"]);
    assert!(signs(&mut session).iter().all(|signs| *signs == [false; 2]));
    // A found line that the file joins with the one before it is complete.
    session.press("C-x o C-x b");
    session.write("notes.txt");
    session.press("RET M-< C-n C-n C-n C-a DEL C-x o");
    assert_eq!(rows(&mut session)[..3], ["notes.txt", "1 more than one", "3 threesomeone"]);
}

#[test]
fn a_replacement_in_the_results_works_when_the_last_line_is_gone() {
    let mut session = results_of("apple", "apple\nfour\napple\nfive\n");
    session.press("C-x o M-< C-n C-n C-k C-k C-x o");
    assert_eq!(rows(&mut session), ["src/lib.rs", "1 apple", ""]);
    session.press("M-< M-%");
    session.write("apple");
    session.press("RET");
    session.write("pear");
    session.press("C-RET");
    assert_eq!(rows(&mut session), ["src/lib.rs", "1 pear", ""]);
    assert_eq!(other(&mut session), "pear\nfour\nfive\n");
    // All lines are gone.
    session.press("C-x o M-< C-k C-k C-x o M-< M-%");
    session.write("apple");
    assert_eq!(rows(&mut session), ["src/lib.rs", "", ""]);
    assert_eq!(note(&mut session), "No match");
}

#[test]
fn an_undo_in_the_results_always_goes_on_to_older_changes() {
    let text = "one needle\ntwo\nthree needle\nfour\n";
    let mut session = results_of("needle", text);
    session.press("M-< C-n C-e");
    session.write("s");
    // The file joins the two lines, and then changes in a different one.
    session.press("C-x o M-< M-f C-SPC C-n C-n C-w");
    session.press("M-< C-n");
    session.write("new");
    session.press("C-x o");
    let mut texts = vec![session.text()];
    for _ in 0..10 {
        session.press("C-/");
        texts.push(session.text());
    }
    let last = texts.last().cloned().unwrap();
    texts.dedup();
    assert!(texts.len() < 5, "{texts:?}");
    session.press("C-x o C-/ C-/ C-/ C-/ C-/ C-/");
    assert_eq!(session.text(), text);
    session.press("C-x o");
    assert_eq!(rows(&mut session), ["src/lib.rs", "1 one needle", "3 three needle"], "{last}");
}

#[test]
fn an_undo_in_one_file_leaves_the_rest_to_the_results() {
    let mut session = results();
    session.press("M-< M-%");
    session.write("one");
    session.press("RET");
    session.write("two");
    session.press("C-RET");
    open_notes(&mut session, NOTES);
    let replaced = LIB.replace("one", "two");
    assert_eq!(other(&mut session), replaced);
    session.press("C-x o C-/ C-x o");
    assert_eq!(other(&mut session), LIB);
    assert_eq!(rows(&mut session)[..3], ["notes.txt", "1 two", "4 sometwo"]);
    // This undoes the rest of the replacement.
    session.press("C-/");
    assert_eq!(other(&mut session), LIB);
    let old = results().text();
    assert_eq!(session.text(), old);
    session.press("C-S-z");
    assert_eq!(other(&mut session), replaced);
    assert_eq!(session.text(), old.replace("one", "two"));
}

#[test]
fn a_file_closed_without_a_save_has_its_old_lines_in_the_results() {
    let mut session = results();
    session.press("M-> C-b");
    session.write("ab");
    assert_eq!(rows(&mut session)[5], "5     let one = oneab;");
    session.press("C-x o C-x k d");
    assert_eq!(name(&mut session), "*search*");
    assert_eq!(rows(&mut session)[5], "5     let one = one;");
}

#[test]
fn a_refused_edit_in_the_results_tells_the_reason() {
    let mut session = results();
    let all = session.text();
    let reason = "Paths and line ends cannot be changed in *search*";
    session.press("M-<");
    session.write("x");
    assert_eq!(session.editor.message(), reason);
    session.press("C-n");
    assert_eq!(session.editor.message(), "");
    session.press("C-SPC C-n C-n C-w");
    assert_eq!(session.editor.message(), reason);
    assert_eq!(session.text(), all);
}

proptest! {
    #[test]
    fn the_results_always_have_the_lines_of_the_files(
        steps in prop::collection::vec((0usize..12, 0usize..2, 0usize..8, 0usize..20), 1..25),
    ) {
        let mut window = Window { session: results() };
        let original = window.session.text();
        for (step, place, line, column) in steps {
            let work = |session: &mut Session| {
                if step > 3 {
                    session.press("M-<");
                    for _ in 0..line {
                        session.press("C-n");
                    }
                    for _ in 0..column {
                        session.press("C-f");
                    }
                }
                match step {
                    0 | 1 => session.press("C-/"),
                    2 => session.press("C-S-z"),
                    3 => session.write("z"),
                    4 | 5 => session.write("ab"),
                    6 => session.press("DEL"),
                    7 => session.press("C-d C-d"),
                    // In the results, RET opens the file.
                    8 => {
                        let effects = session.editor.paste("c\nd");
                        session.take(effects);
                    }
                    9 => session.press("C-SPC C-n C-w"),
                    10 => session.press("C-k C-k"),
                    // In the results, this changes several files.
                    _ => {
                        session.press("M-%");
                        session.write("e");
                        session.press("RET");
                        session.write("E");
                        session.press("C-RET C-g");
                    }
                }
            };
            if place == 0 { work(&mut window.session) } else { window.above(work) }
            window.answer_opens();
            window.fits()?;
        }
        // An undo in the results always comes to an end.
        window.session.press(&["C-/"; 60].join(" "));
        window.answer_opens();
        let end = window.session.text();
        window.session.press("C-/");
        prop_assert_eq!(window.session.text(), end);
        window.fits()?;
        // The original files have the original results.
        window.above(|session| session.press(&["C-/"; 100].join(" ")));
        prop_assert_eq!(window.text_of("lib.rs"), LIB);
        if window.has_notes() {
            window.above(|session| {
                session.press("C-x b");
                session.write("notes.txt");
                session.press("RET");
                session.press(&["C-/"; 100].join(" "));
            });
            prop_assert_eq!(window.text_of("notes.txt"), NOTES);
        }
        window.fits()?;
        prop_assert_eq!(window.session.text(), original);
    }
}

const REASON: &str = "The host process exited";

/// Ends the host. A new one starts at once only after a long run.
fn end_host(session: &mut Session, is_long: bool) {
    session.calls.clear();
    session.effects.clear();
    let ran = if is_long { Duration::from_mins(1) } else { Duration::ZERO };
    let effects = session.editor.disconnect(REASON, ran);
    session.take(effects);
}

fn opens<'a>(session: &'a Session) -> Vec<&'a str> {
    let path = |call: &'a Call| match call {
        Call::Open { path } => Some(path.as_str()),
        _ => None,
    };
    session.calls.iter().filter_map(|request| path(&request.call)).collect()
}

#[test]
fn a_new_host_continues_the_search() {
    let notes = || Ok(found("one", &[("notes.txt", NOTES)]));
    let mut session = session();
    session.write("one");
    session.press("RET");
    end_host(&mut session, true);
    assert_eq!(searches(&session).len(), 1);
    session.answer(notes());
    assert!(session.editor.prompt().is_none());
    assert_eq!(name(&mut session), "*search*");

    // If the host ended soon after its start, the next key starts a new one.
    session.press("C-x p g o n RET");
    end_host(&mut session, false);
    assert_eq!(session.effects, []);
    assert_eq!(note(&mut session), REASON);
    session.press("RET");
    assert_eq!(note(&mut session), REASON);
    session.press("e");
    assert_eq!(session.effects, [Effect::StartHost]);
    assert_eq!(note(&mut session), "Searching");
    session.answer(notes());
    assert_eq!(note(&mut session), "1 of 2 in 1 file");
}

#[test]
fn a_new_host_opens_the_files_for_a_replacement() {
    let replace = || {
        let mut session = session();
        session.press("C-g C-x p r");
        session.write("one");
        session.answer(Ok(found("one", &[("notes.txt", NOTES), ("src/lib.rs", LIB)])));
        session.press("RET");
        session.write("two");
        session
    };
    let is_replaced = |session: &mut Session| {
        assert!(session.editor.prompt().is_none());
        assert_eq!(opens(session).last(), Some(&"/work/notes.txt"));
        open_notes(session, NOTES);
        assert_eq!(session.text(), RESULTS.replace("one", "two"));
        session.press("C-x b");
        session.write("notes.txt");
        session.press("RET");
        assert_eq!(session.text(), NOTES.replace("one", "two"));
    };
    // The host ends before the replacement.
    let mut session = replace();
    end_host(&mut session, false);
    session.press("C-RET");
    assert_eq!(session.editor.message(), "Replaced 5 matches in 2 files");
    is_replaced(&mut session);
    // It ends while the file opens.
    let mut session = replace();
    session.press("C-RET");
    end_host(&mut session, true);
    is_replaced(&mut session);
    // Without a new host, the file does not change.
    let mut session = replace();
    session.press("C-RET");
    end_host(&mut session, false);
    assert_eq!(session.editor.message(), REASON);
    assert!(session.text().starts_with("notes.txt\none\nsomeone\nsrc/lib.rs\n    let two"));
}

#[test]
fn a_match_far_below_has_room_for_its_line_number() {
    let text = "\n".repeat(999_999) + "one";
    let mut session = results_of("one", &text);
    assert_eq!(session.editor.screen(30, 80).more_digits, 2);
    assert!(rows(&mut session).iter().any(|row| row.starts_with("1000000")));
    // The second match is below the first one, and only its number has six digits.
    let mut session = results_of("one", &("\n".repeat(99_998) + "one\none"));
    assert_eq!(session.editor.screen(30, 80).more_digits, 1);
}
