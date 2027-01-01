//! The journal with its files on the disk. A window that crashes ends without its last jobs.
#![expect(clippy::unwrap_used, clippy::panic, reason = "a test fails with a panic")]

mod session;
#[path = "session/window.rs"]
mod window;

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use tempfile::TempDir;
use text_editor_protocol::{Answer, Call, Event, FileChange, FileId, Problem, Reply};
use text_editor_text::{Change, Edit};
use text_editor_window::{Effect, News};
use window::{ID, Window, data};

fn files(data: &TempDir) -> Vec<PathBuf> {
    let folder = fs::read_dir(data.path().join("journal")).into_iter().flatten();
    folder.map(|file| file.unwrap().path()).collect()
}

/// The state of a file that has its text from the disk again.
fn assert_has_text_of_disk(window: &mut Window, text: &str) {
    assert_eq!(window.text(), text);
    assert_eq!(window.edits(), 0);
    assert!(!window.message().contains("Recovered"), "{}", window.message());
}

#[test]
fn unsaved_text_is_back_after_a_crash() {
    let data = data();
    let mut window = Window::with(&data, "/a.rs", "one\n");
    window.write("two ");
    drop(window);
    let mut window = Window::new(&data);
    let question = "a.rs has unsaved changes from an earlier session. Open it? \
                    C-c y for yes, C-c n for no";
    assert_eq!(window.message(), question);
    window.press("C-c y");
    window.answer_open(ID, "/a.rs", "one\n");
    assert_eq!(window.text(), "two one\n");
    let message = "Recovered the unsaved changes of a.rs. M-x revert-file discards them";
    assert_eq!(window.message(), message);
    // The host gets the unsaved text.
    assert_eq!(window.edits(), 1);
    assert_eq!(window.session.editor.document().selections().primary().head, 4);
    window.press("C-/");
    assert_eq!(window.text(), "one\n");
    window.press("C-S-z");
    assert_eq!(window.text(), "two one\n");
}

/// The journal of each file has the other files of a rename.
#[test]
fn an_undo_of_a_rename_after_a_crash_changes_each_file() {
    let data = data();
    let other = FileId(8);
    let mut window = Window::with(&data, "/a.rs", "one");
    window.open(other, "/b.rs", "one");
    window.press("C-c r DEL DEL DEL t w o RET");
    let change = |path: &str| {
        let change = Change::new(vec![Edit::new(0..3, "two")]).unwrap();
        FileChange { path: path.into(), change }
    };
    let id = window.session.last(|call| matches!(call, Call::Rename { .. }));
    window.reply(id, Ok(Answer::Changes(vec![change("/a.rs"), change("/b.rs")])));
    assert_eq!(window.message(), "Renamed in 2 files");
    drop(window);

    let mut window = Window::new(&data);
    window.press("C-c n");
    window.open(ID, "/a.rs", "one");
    assert_eq!(window.text(), "two");
    window.press("C-/");
    assert_eq!(window.message(), "Undone in 1 file, but not in b.rs");
    window.press("C-S-z");
    window.open(other, "/b.rs", "one");
    assert_eq!(window.text(), "two");
    window.press("C-/");
    assert_eq!(window.message(), "Undone in 2 files");
    assert_eq!(window.text(), "one");
    window.press("C-x b RET");
    assert_eq!(window.text(), "one");
    window.press("C-S-z");
    assert_eq!(window.message(), "Redone in 2 files");
}

/// The rows of the long lines belong to the unsaved text, and the row of the cursor is visible.
#[test]
fn recovered_prose_has_its_rows_and_its_place() {
    let data = data();
    let paragraph = "one two three four five six seven eight nine ten\n";
    let disk = paragraph.repeat(5);
    let mut window = Window::with(&data, "/notes.md", &disk);
    window.press("M->");
    window.write(&paragraph.replace('\n', "").repeat(2));
    window.write(" end");
    let text = window.text();
    drop(window);

    let mut window = Window::new(&data);
    window.session.editor.set_size(6, 21);
    window.session.editor.screen(6, 21);
    window.press("C-c y");
    window.answer_open(ID, "/notes.md", &disk);
    assert_eq!(window.text(), text);
    // The message about the recovery covers a row of the text until the next key.
    window.press("C-g");
    let rows = |window: &mut Window| -> Vec<_> {
        let rows = window.session.editor.screen(6, 21).rows;
        rows.iter().map(|row| (row.line, row.start, !row.cursors.is_empty())).collect()
    };
    let end = [(6, 0, false), (6, 19, false), (6, 40, false), (6, 56, false), (6, 76, false)];
    assert_eq!(rows(&mut window), [&end[..], &[(6, 97, true)]].concat());
    // The undo returns to the rows of the text on the disk.
    while window.text() != disk {
        window.press("C-/");
    }
    assert_eq!(rows(&mut window), [(6, 0, true)]);
    window.press("C-p");
    assert_eq!(rows(&mut window), [(5, 40, true), (6, 0, false)]);
}

#[test]
fn a_file_that_is_opened_by_hand_answers_the_question() {
    let data = data();
    let mut window = Window::with(&data, "/a.rs", "one\n");
    window.write("two ");
    window.open(FileId(8), "/b.rs", "");
    window.write("three");
    drop(window);
    let mut window = Window::new(&data);
    let question = "a.rs and b.rs have unsaved changes from an earlier session. Open them? \
                    C-c y for yes, C-c n for no";
    assert_eq!(window.message(), question);
    window.open(ID, "/a.rs", "one\n");
    window.press("C-f");
    assert!(window.message().starts_with("b.rs has unsaved changes"), "{}", window.message());
    window.press("C-c y");
    window.answer_open(FileId(8), "/b.rs", "");
    assert_eq!(window.text(), "three");
    window.press("C-f");
    assert_eq!(window.message(), "");
}

#[test]
fn several_files_have_one_message() {
    let data = data();
    let mut window = Window::new(&data);
    for (id, path) in [(1, "/a.rs"), (2, "/b.rs"), (3, "/c.rs")] {
        window.open(FileId(id), path, "");
        window.write("text");
    }
    drop(window);
    let mut window = Window::new(&data);
    assert!(window.message().starts_with("a.rs and 2 other files have"), "{}", window.message());
    window.press("C-c y");
    for (id, path) in [(1, "/a.rs"), (2, "/b.rs"), (3, "/c.rs")] {
        window.answer_open(FileId(id), path, "");
        assert_eq!(window.text(), "text");
    }
    let message = "Recovered the unsaved changes of a.rs, b.rs and c.rs";
    assert_eq!(window.message(), message);
}

#[test]
fn unsaved_text_stays_after_the_answer_no() {
    let data = data();
    let mut window = Window::with(&data, "/a.rs", "one\n");
    window.write("two ");
    drop(window);
    let mut window = Window::new(&data);
    window.message();
    window.press("C-c n");
    let message = "The journal keeps the unsaved changes. Run recover-files to open them";
    assert_eq!(window.message(), message);
    window.press("M-x");
    window.write("recover-files");
    window.press("RET");
    window.hear();
    window.answer_open(ID, "/a.rs", "one\n");
    assert_eq!(window.text(), "two one\n");
}

#[test]
fn without_unsaved_text_there_is_nothing_to_recover() {
    let data = data();
    let mut window = Window::with(&data, "/a.rs", "one\n");
    window.write("two ");
    window.save();
    drop(window);
    let mut window = Window::new(&data);
    assert_eq!(window.message(), "");
    window.press("M-x");
    window.write("recover-files");
    window.press("RET");
    window.hear();
    assert_eq!(window.message(), "No earlier session has left unsaved changes");
}

#[test]
fn the_undo_steps_survive_a_restart() {
    let data = data();
    let mut window = Window::with(&data, "/a.rs", "one\n");
    window.write("two ");
    window.save();
    window.write("three ");
    window.save();
    window.quit();
    let mut window = Window::new(&data);
    assert_eq!(window.message(), "");
    window.open(ID, "/a.rs", "two three one\n");
    assert_has_text_of_disk(&mut window, "two three one\n");
    assert_eq!(window.session.editor.document().selections().primary().head, 0);
    window.press("C-/");
    assert_eq!(window.text(), "two one\n");
    window.press("C-/");
    assert_eq!(window.text(), "one\n");
    window.save();
    window.quit();
    let mut window = Window::with(&data, "/a.rs", "one\n");
    assert_has_text_of_disk(&mut window, "one\n");
    window.press("C-/");
    assert_eq!(window.text(), "one\n");
}

#[test]
fn a_file_that_changed_on_the_disk_keeps_its_undo_steps() {
    let data = data();
    let mut window = Window::with(&data, "/a.rs", "one\n");
    window.write("two ");
    window.save();
    window.quit();
    let mut window = Window::with(&data, "/a.rs", "two one\nfrom another program\n");
    assert_has_text_of_disk(&mut window, "two one\nfrom another program\n");
    window.quit();
    let mut window = Window::with(&data, "/a.rs", "two one\nfrom another program\n");
    window.press("C-/");
    assert_eq!(window.text(), "two one\n");
    window.press("C-/");
    assert_eq!(window.text(), "one\n");
}

#[test]
fn a_save_asks_if_the_file_changed_on_the_disk_since_the_crash() {
    let data = data();
    let mut window = Window::with(&data, "/a.rs", "one\n");
    window.write("two ");
    drop(window);
    let mut window = Window::with(&data, "/a.rs", "another\n");
    assert_eq!(window.text(), "two one\n");
    let message = "Recovered the unsaved changes of a.rs. The file also changed on disk, so saving \
                   asks before it overwrites it";
    assert_eq!(window.message(), message);
    window.press("C-x C-s");
    assert_eq!(window.message(), "a.rs changed on disk. Overwrite it? (y/n) ");
}

#[test]
fn a_deleted_file_is_recovered_and_the_message_says_both() {
    let data = data();
    let mut window = Window::with(&data, "/a.rs", "one\n");
    window.write("two ");
    drop(window);
    let mut window = Window::with(&data, "/a.rs", "");
    window.session.editor.hear(Event::New { file: ID, folder: None });
    assert_eq!(window.text(), "two one\n");
    let message = "Recovered the unsaved changes of a.rs. The file was deleted on disk, and C-x C-s \
                   creates it again";
    assert_eq!(window.message(), message);
}

/// The host has written the file, but the window has not heard of it.
#[test]
fn text_that_is_on_the_disk_is_not_recovered() {
    let data = data();
    let mut window = Window::with(&data, "/a.rs", "one\n");
    window.write("two ");
    drop(window);
    let mut window = Window::with(&data, "/a.rs", "two one\n");
    assert_has_text_of_disk(&mut window, "two one\n");
    drop(window);
    assert_eq!(Window::new(&data).message(), "");
}

#[test]
fn a_redo_brings_the_changes_back_that_the_user_discarded() {
    for keys in ["C-x C-c y", "C-x k d"] {
        let data = data();
        let mut window = Window::with(&data, "/a.rs", "one\n");
        window.write("two ");
        window.save();
        window.write("three ");
        window.press(keys);
        assert!(keys.contains('k') || window.session.effects.contains(&Effect::Quit));
        drop(window);
        let mut window = Window::new(&data);
        assert_eq!(window.message(), "", "{keys}");
        window.open(ID, "/a.rs", "two one\n");
        assert_has_text_of_disk(&mut window, "two one\n");
        window.press("C-S-z");
        assert_eq!(window.text(), "two three one\n");
    }
}

#[test]
fn a_file_can_close_and_open_again() {
    let data = data();
    let mut window = Window::with(&data, "/a.rs", "one\n");
    window.write("two ");
    window.save();
    window.press("C-x k");
    window.open(FileId(8), "/a.rs", "two one\n");
    window.press("C-/");
    assert_eq!(window.text(), "one\n");
}

/// The window closes the file before the host has answered.
#[test]
fn a_file_that_closes_during_its_save_keeps_its_undo_steps() {
    let data = data();
    let mut window = Window::with(&data, "/a.rs", "one\n");
    window.session.editor.set_formats(false);
    window.write("two ");
    window.press("C-x C-s C-x k d");
    window.quit();
    let mut window = Window::new(&data);
    assert_eq!(window.message(), "");
    window.open(ID, "/a.rs", "two one\n");
    window.press("C-/");
    assert_eq!(window.text(), "one\n");
}

#[test]
fn the_steps_follow_a_file_to_its_new_name() {
    let data = data();
    let mut window = Window::with(&data, "/a.rs", "one\n");
    window.write("two ");
    window.press("C-x C-w");
    window.write("b.rs");
    window.press("RET");
    let id = window.session.last(|call| matches!(call, Call::SaveAs { .. }));
    let text = "two one\n".to_owned();
    window.session.reply(id, Ok(Answer::Opened { file: FileId(8), path: "/b.rs".into(), text }));
    window.follow();
    window.write("three ");
    drop(window);
    let mut window = Window::new(&data);
    assert!(window.message().starts_with("b.rs has unsaved changes"), "{}", window.message());
    window.open(FileId(8), "/b.rs", "two one\n");
    assert_eq!(window.text(), "two three one\n");
    window.press("C-/ C-/");
    assert_eq!(window.text(), "one\n");
    window.open(ID, "/a.rs", "one\n");
    assert_eq!(window.text(), "one\n");
}

/// The file at the new path has a journal of its own.
#[test]
fn a_file_that_replaces_another_one_also_replaces_its_steps() {
    let data = data();
    let mut window = Window::with(&data, "/b.rs", "old\n");
    window.write("very ");
    window.save();
    window.quit();
    let mut window = Window::with(&data, "/a.rs", "one\n");
    window.write("two ");
    window.press("C-x C-w");
    window.write("b.rs");
    window.press("RET");
    let id = window.session.last(|call| matches!(call, Call::SaveAs { .. }));
    let text = "two one\n".to_owned();
    let answer = Answer::Opened { file: FileId(8), path: "/b.rs".into(), text };
    let reply = Reply { id, result: Ok(answer) };
    let news = window.journal.reader().before(&News::Reply(reply.clone())).unwrap();
    window.session.editor.hear_journal(news);
    window.session.editor.receive(reply);
    window.follow();
    window.press("C-x k");
    window.open(FileId(9), "/b.rs", "two one\n");
    assert_eq!(window.text(), "two one\n");
    window.press("C-/");
    assert_eq!(window.text(), "one\n");
}

/// The first save makes space on the disk.
#[test]
fn a_save_gives_the_journal_another_chance() {
    let data = data();
    fs::write(data.path().join("journal"), "a file in place of the folder").unwrap();
    let mut window = Window::with(&data, "/a.rs", "one\n");
    window.write("two ");
    window.hear();
    fs::remove_file(data.path().join("journal")).unwrap();
    window.save();
    window.quit();
    let mut window = Window::with(&data, "/a.rs", "two one\n");
    window.press("C-/");
    assert_eq!(window.text(), "one\n");
}

#[test]
fn the_text_of_scratch_is_back_after_a_crash() {
    let data = data();
    let mut window = Window::new(&data);
    window.write("an idea");
    drop(window);
    let mut window = Window::new(&data);
    assert!(window.message().starts_with("*scratch* has unsaved changes"), "{}", window.message());
    window.press("C-c y");
    window.hear();
    assert_eq!(window.text(), "an idea");
    assert_eq!(window.message(), "Recovered the unsaved changes of *scratch*");
    window.press("C-/");
    assert_eq!(window.text(), "an ");
    window.quit();
    assert_eq!(Window::new(&data).message(), "");
    assert_eq!(files(&data), Vec::<PathBuf>::new());
}

#[test]
fn an_earlier_scratch_does_not_replace_new_text() {
    let data = data();
    let mut window = Window::new(&data);
    window.write("an idea");
    drop(window);
    let mut window = Window::new(&data);
    window.message();
    window.write("new");
    window.message();
    window.press("C-c y");
    assert_eq!(window.text(), "new");
    let message = "Save *scratch* first, and run recover-files again for the earlier one";
    assert_eq!(window.message(), message);
    drop(window);
    // Now two of them wait.
    let mut window = Window::new(&data);
    window.message();
    window.press("C-c y");
    window.hear();
    let first = window.text();
    window.quit();
    let mut texts = vec![first];
    let mut window = Window::new(&data);
    window.message();
    window.press("C-c y");
    window.hear();
    texts.push(window.text());
    texts.sort();
    assert_eq!(texts, ["an idea", "new"]);
}

#[test]
fn without_a_host_the_next_session_has_the_unsaved_text() {
    let data = data();
    let mut window = Window::with(&data, "/a.rs", "one\n");
    window.write("two ");
    window.session.editor.disconnect("The host process exited", Duration::ZERO);
    window.write("three ");
    window.press("C-x C-s");
    window.session.editor.disconnect("The host process exited", Duration::ZERO);
    let message = "The host process exited, so a.rs is not saved. The next start can recover it";
    assert_eq!(window.message(), message);
    window.press("C-x C-c");
    let question = "a.rs is not saved, but the next start can recover it. Quit anyway? (y/n) ";
    assert_eq!(window.message(), question);
    window.press("n");
    window.quit();
    let mut window = Window::new(&data);
    assert!(window.message().starts_with("a.rs has unsaved changes"), "{}", window.message());
    window.open(ID, "/a.rs", "one\n");
    assert_eq!(window.text(), "two three one\n");
}

#[test]
fn two_windows_with_a_file_have_a_journal_each() {
    let data = data();
    let mut first = Window::with(&data, "/a.rs", "one\n");
    first.write("two ");
    let mut second = Window::new(&data);
    // The first one still runs.
    assert_eq!(second.message(), "");
    second.open(ID, "/a.rs", "one\n");
    assert_eq!(second.text(), "one\n");
    second.write("three ");
    drop(first);
    drop(second);
    let mut texts = Vec::new();
    for _ in 0..2 {
        let mut window = Window::with(&data, "/a.rs", "one\n");
        texts.push(window.text());
        window.save();
        window.quit();
    }
    texts.sort();
    assert_eq!(texts, ["three one\n", "two one\n"]);
}

/// The computer has crashed during a write.
#[test]
fn an_incomplete_part_at_the_end_is_ignored() {
    let data = data();
    let mut window = Window::with(&data, "/a.rs", "one\n");
    window.write("two ");
    drop(window);
    let [file] = &files(&data)[..] else { panic!("not one file") };
    let bytes = fs::read(file).unwrap();
    fs::write(file, &bytes[..bytes.len() - 3]).unwrap();
    let mut window = Window::with(&data, "/a.rs", "one\n");
    assert_eq!(window.text(), "twoone\n");
    window.write(" and");
    drop(window);
    let window = Window::with(&data, "/a.rs", "one\n");
    assert_eq!(window.text(), "two andone\n");
}

#[test]
fn a_file_that_is_no_journal_is_ignored() {
    for content in [&b""[..], b"journal", b"journal11", b"journal21\0\0\0\0\0\0\0\0", b"text\n"] {
        let data = data();
        let mut window = Window::with(&data, "/a.rs", "one\n");
        window.write("two ");
        drop(window);
        let [file] = &files(&data)[..] else { panic!("not one file") };
        fs::write(file, content).unwrap();
        let mut window = Window::new(&data);
        assert_eq!(window.message(), "");
        window.open(ID, "/a.rs", "one\n");
        assert_has_text_of_disk(&mut window, "one\n");
        window.write("new ");
        drop(window);
        let window = Window::with(&data, "/a.rs", "one\n");
        assert_eq!(window.text(), "new one\n");
    }
}

#[test]
fn only_old_files_without_unsaved_text_are_deleted() {
    let data = data();
    let mut window = Window::with(&data, "/saved.rs", "one\n");
    window.write("two ");
    window.save();
    window.open(FileId(8), "/unsaved.rs", "one\n");
    window.write("two ");
    drop(window);
    let age = |days: u64| {
        let time = SystemTime::now() - Duration::from_hours(days * 24);
        for file in files(&data) {
            File::options().write(true).open(file).unwrap().set_modified(time).unwrap();
        }
    };
    age(29);
    drop(Window::new(&data));
    assert_eq!(files(&data).len(), 2);
    age(31);
    let mut window = Window::new(&data);
    assert_eq!(files(&data).len(), 1);
    assert!(window.message().starts_with("unsaved.rs has unsaved changes"));
}

#[test]
fn a_journal_that_cannot_be_written_is_told_once() {
    let data = data();
    fs::write(data.path().join("journal"), "a file in place of the folder").unwrap();
    let mut window = Window::with(&data, "/a.rs", "one\n");
    window.write("t");
    window.hear();
    let start = "The journal could not store the changes, so a crash would lose them: ";
    assert!(window.message().starts_with(start), "{}", window.message());
    window.write("w");
    window.hear();
    assert_eq!(window.message(), "");
    fs::remove_file(data.path().join("journal")).unwrap();
    window.write("o ");
    drop(window);
    assert_eq!(Window::with(&data, "/a.rs", "one\n").text(), "two one\n");
}

#[cfg(unix)]
#[test]
fn only_the_user_can_read_the_journal() {
    use std::os::unix::fs::PermissionsExt;
    let data = data();
    let mut window = Window::with(&data, "/a.rs", "one\n");
    window.write("two ");
    drop(window);
    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&data.path().join("journal")), 0o700);
    assert_eq!(files(&data).iter().map(|file| mode(file)).collect::<Vec<_>>(), [0o600]);
}

#[test]
fn a_failed_open_leaves_the_unsaved_text() {
    let data = data();
    let mut window = Window::with(&data, "/a.rs", "one\n");
    window.write("two ");
    drop(window);
    let mut window = Window::new(&data);
    window.message();
    window.press("C-c y");
    window.session.answer(Err(Problem::System("Permission denied".into())));
    drop(window);
    assert!(Window::new(&data).message().starts_with("a.rs has unsaved changes"));
}
