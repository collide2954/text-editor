#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod shared;

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use shared::HOST;
use tempfile::TempDir;
use text_editor_host::{Files, serve};
use text_editor_protocol::{
    Answer, Call, FileId, FromHost, LONGEST_FILE, LONGEST_FRAME, Problem, Reply, Request, VERSION,
    read, write,
};
use text_editor_text::{Change, Edit};

const HELLO: Call = Call::Hello { version: VERSION };

fn ask(calls: Vec<Call>) -> Vec<Result<Answer, Problem>> {
    let mut input = Vec::new();
    for (id, call) in (0..).zip(calls) {
        write(&mut input, &Request { id, call }).unwrap();
    }
    let mut output = Vec::new();
    serve(Path::new("no data"), Path::new(HOST), &mut input.as_slice(), &mut output).unwrap();
    let mut reader = output.as_slice();
    let (mut results, mut last) = (Vec::new(), None);
    while let Some(message) = read(&mut reader).unwrap() {
        let FromHost::Reply(Reply { id, result }) = message else { continue };
        assert!(last.is_none_or(|last| last < id));
        last = Some(id);
        results.push(result);
    }
    results
}

fn open(path: &Path) -> Call {
    Call::Open { path: path.to_str().unwrap().to_owned() }
}

fn edit(range: std::ops::Range<usize>, text: &str) -> Call {
    let change = Change::new(vec![Edit::new(range, text)]).unwrap();
    Call::Edit { file: FileId(0), change }
}

const SAVE: Call = Call::Save { file: FileId(0), overwrite: false };

#[test]
fn a_file_opens_changes_and_saves() {
    let folder = TempDir::new().unwrap();
    let path = folder.path().join("main.rs");
    fs::write(&path, "fn main() {}\n").unwrap();
    let results = ask(vec![HELLO, open(&path), edit(3..7, "start"), SAVE]);
    assert_eq!(results[0], Ok(Answer::Hello { version: VERSION }));
    assert!(matches!(&results[1], Ok(Answer::Opened { text, .. }) if text == "fn main() {}\n"));
    assert_eq!(results[2..], [Ok(Answer::Done)]);
    assert_eq!(fs::read_to_string(&path).unwrap(), "fn start() {}\n");
    assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 1);
}

#[test]
fn windows_line_ends_stay_on_disk_and_never_reach_the_window() {
    let folder = TempDir::new().unwrap();
    let path = folder.path().join("a.txt");
    fs::write(&path, "one\r\ntwo\r\n").unwrap();
    let results = ask(vec![HELLO, open(&path), edit(3..3, "\n1.5"), SAVE]);
    assert!(matches!(&results[1], Ok(Answer::Opened { text, .. }) if text == "one\ntwo\n"));
    assert_eq!(fs::read(&path).unwrap(), b"one\r\n1.5\r\ntwo\r\n");
}

#[test]
fn a_byte_order_mark_stays_on_disk_and_never_reaches_the_window() {
    let folder = TempDir::new().unwrap();
    let path = folder.path().join("a.txt");
    fs::write(&path, "\u{feff}one\r\n").unwrap();
    let results = ask(vec![HELLO, open(&path), edit(0..0, "x"), SAVE]);
    assert!(matches!(&results[1], Ok(Answer::Opened { text, .. }) if text == "one\n"));
    assert_eq!(fs::read_to_string(&path).unwrap(), "\u{feff}xone\r\n");
}

#[test]
fn a_file_with_mixed_line_ends_is_saved_as_it_was() {
    let folder = TempDir::new().unwrap();
    let path = folder.path().join("a.txt");
    fs::write(&path, "one\r\ntwo\nthree\r").unwrap();
    ask(vec![HELLO, open(&path), edit(0..0, "x"), SAVE]);
    assert_eq!(fs::read(&path).unwrap(), b"xone\r\ntwo\nthree\r");
}

#[test]
fn a_new_file_starts_empty_and_appears_at_the_save() {
    let folder = TempDir::new().unwrap();
    let path = folder.path().join("new.txt");
    let results = ask(vec![HELLO, open(&path)]);
    assert!(matches!(&results[1], Ok(Answer::Opened { text, .. }) if text.is_empty()));
    assert!(!path.exists());
    ask(vec![HELLO, open(&path), edit(0..0, "hi\n"), SAVE]);
    assert_eq!(fs::read_to_string(&path).unwrap(), "hi\n");
}

#[test]
fn a_path_can_start_at_the_home_folder() {
    let home = env::home_dir().unwrap();
    let opened = |path: &str| {
        let results = ask(vec![HELLO, Call::Open { path: path.into() }]);
        let Ok(Answer::Opened { path, .. }) = &results[1] else { panic!("{results:?}") };
        PathBuf::from(path)
    };
    assert_eq!(opened("~/not there/a.rs"), home.join("not there").join("a.rs"));
    let here = env::current_dir().unwrap();
    assert_eq!(opened("~other/a.rs"), here.join("~other").join("a.rs"));
}

#[test]
fn a_file_that_is_not_text_does_not_open() {
    let folder = TempDir::new().unwrap();
    let path = folder.path().join("a.bin");
    fs::write(&path, [0xff, 0xfe, 0]).unwrap();
    assert_eq!(ask(vec![HELLO, open(&path)])[1], Err(Problem::NotText));
}

#[test]
fn a_file_that_fits_in_no_message_does_not_end_the_host() {
    let folder = TempDir::new().unwrap();
    let (long, short) = (folder.path().join("long.txt"), folder.path().join("short.txt"));
    fs::File::create(&long).unwrap().set_len(u64::from(LONGEST_FRAME)).unwrap();
    fs::write(&short, "a").unwrap();
    let results = ask(vec![HELLO, open(&long), open(&short)]);
    assert!(matches!(&results[1], Err(Problem::System(_))));
    assert!(matches!(&results[2], Ok(Answer::Opened { text, .. }) if text == "a"));
}

#[test]
fn a_file_with_a_refused_edit_is_not_saved_until_its_text_is_replaced() {
    let folder = TempDir::new().unwrap();
    let path = folder.path().join("a.txt");
    fs::write(&path, "abc").unwrap();
    let replace = Call::Replace { file: FileId(0), text: "whole".into(), edits: 3 };
    let calls =
        vec![HELLO, open(&path), edit(2..9, "x"), edit(0..0, "y"), SAVE, replace, edit(0..0, "a ")];
    let refused = Err(Problem::OutOfSync { file: FileId(0) });
    let results = ask(calls.clone());
    assert_eq!(results[2..], [refused.clone(), refused.clone(), refused, Ok(Answer::Done)]);
    assert_eq!(fs::read_to_string(&path).unwrap(), "abc");
    ask([calls, vec![SAVE]].concat());
    assert_eq!(fs::read_to_string(&path).unwrap(), "a whole");
}

#[test]
fn a_window_of_another_version_is_told_so() {
    let results = ask(vec![Call::Hello { version: VERSION + 1 }, SAVE]);
    assert_eq!(results, [Err(Problem::Version { host: VERSION }), Err(Problem::NoHello)]);
}

#[test]
fn a_closed_file_is_unknown() {
    let folder = TempDir::new().unwrap();
    let path = folder.path().join("a.txt");
    let results = ask(vec![HELLO, open(&path), Call::Close { file: FileId(0) }, SAVE]);
    assert_eq!(results[3], Err(Problem::UnknownFile));
}

#[test]
fn a_file_that_another_program_changed_is_not_overwritten() {
    let folder = TempDir::new().unwrap();
    let path = folder.path().join("a.txt");
    fs::write(&path, "mine").unwrap();
    let mut files = Files::default();
    let Ok(Answer::Opened { file, .. }) = files.open(path.to_str().unwrap()) else {
        panic!("the file did not open");
    };
    fs::write(&path, "theirs, and longer").unwrap();
    assert_eq!(files.save(file, false), Err(Problem::ChangedOnDisk));
    assert_eq!(fs::read_to_string(&path).unwrap(), "theirs, and longer");
    assert_eq!(files.save(file, true), Ok(Answer::Done));
    assert_eq!(fs::read_to_string(&path).unwrap(), "mine");
    assert_eq!(files.save(file, false), Ok(Answer::Done));
}

/// Opens one file directly.
fn opened(path: &Path) -> (Files, FileId) {
    let mut files = Files::default();
    let Ok(Answer::Opened { file, .. }) = files.open(path.to_str().unwrap()) else {
        panic!("the file did not open");
    };
    (files, file)
}

fn change(range: std::ops::Range<usize>, text: &str) -> Change {
    Change::new(vec![Edit::new(range, text)]).unwrap()
}

fn text(text: &str) -> Answer {
    Answer::Text(text.into())
}

fn system(text: &str) -> Problem {
    Problem::System(text.into())
}

#[test]
fn a_file_that_was_only_touched_is_saved_without_a_question() {
    let folder = TempDir::new().unwrap();
    let path = folder.path().join("a.txt");
    fs::write(&path, "one").unwrap();
    let (mut files, file) = opened(&path);
    let time = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
    fs::File::options().write(true).open(&path).unwrap().set_modified(time).unwrap();
    files.edit(file, &change(3..3, "!")).unwrap();
    assert_eq!(files.save(file, false), Ok(Answer::Done));
    fs::write(&path, "one!\r\n").unwrap();
    assert_eq!(files.save(file, false), Err(Problem::ChangedOnDisk));
}

#[test]
fn a_deleted_file_and_its_folder_come_back_with_a_save() {
    let folder = TempDir::new().unwrap();
    let path = folder.path().join("src/a.txt");
    fs::create_dir(folder.path().join("src")).unwrap();
    fs::write(&path, "one").unwrap();
    let (mut files, file) = opened(&path);
    fs::remove_dir_all(folder.path().join("src")).unwrap();
    assert_eq!(files.save(file, false), Ok(Answer::Done));
    assert_eq!(fs::read_to_string(&path).unwrap(), "one");
}

#[test]
fn a_new_file_brings_its_folders() {
    let folder = TempDir::new().unwrap();
    let path = folder.path().join("new/folder/a.txt");
    let results = ask(vec![HELLO, open(&path), edit(0..0, "hi"), SAVE, open(&path)]);
    assert_eq!(fs::read_to_string(&path).unwrap(), "hi");
    assert!(matches!(&results[3], Ok(Answer::Opened { text, .. }) if text == "hi"));
}

#[test]
fn a_file_that_is_loaded_again_is_known_after_the_edit() {
    let folder = TempDir::new().unwrap();
    let path = folder.path().join("a.txt");
    fs::write(&path, "one\n").unwrap();
    let (mut files, file) = opened(&path);
    fs::write(&path, "one\r\ntwo\r\n").unwrap();
    assert_eq!(files.reload(file), Ok(text("one\ntwo\n")));
    assert_eq!(files.text(file).unwrap().to_string(), "one\n");
    // A save before the edit still has the old text.
    assert_eq!(files.save(file, false), Err(Problem::ChangedOnDisk));
    assert_eq!(files.edit(file, &change(4..4, "two\n")), Ok(true));
    assert_eq!(files.edit(file, &change(8..8, "three\n")), Ok(false));
    assert_eq!(files.save(file, false), Ok(Answer::Done));
    assert_eq!(fs::read(&path).unwrap(), b"one\r\ntwo\r\nthree\r\n");
}

#[test]
fn an_edit_between_the_reload_and_its_answer_keeps_the_disk_unknown() {
    let folder = TempDir::new().unwrap();
    let path = folder.path().join("a.txt");
    fs::write(&path, "one").unwrap();
    let (mut files, file) = opened(&path);
    fs::write(&path, "theirs").unwrap();
    assert_eq!(files.reload(file), Ok(text("theirs")));
    assert_eq!(files.edit(file, &change(3..3, "x")), Ok(false));
    assert_eq!(files.edit(file, &change(0..4, "theirs")), Ok(false));
    assert_eq!(files.save(file, false), Err(Problem::ChangedOnDisk));
    fs::remove_file(&path).unwrap();
    assert_eq!(files.reload(file), Err(system("The file does not exist on the disk")));
}

#[test]
fn a_text_is_written_and_opened_under_another_name() {
    let folder = TempDir::new().unwrap();
    let (old, new) = (folder.path().join("a.txt"), folder.path().join("new/b.txt"));
    fs::write(&old, "one\r\ntwo\r\n").unwrap();
    let (mut files, file) = opened(&old);
    files.edit(file, &change(0..0, "x")).unwrap();
    let path = new.to_str().unwrap();
    let Ok(Answer::Opened { file: second, path: shown, text }) =
        files.save_as(Some(file), path, "xone\ntwo\n", false)
    else {
        panic!("the file was not written")
    };
    assert_eq!((second, text.as_str()), (FileId(1), "xone\ntwo\n"));
    assert_eq!(PathBuf::from(shown), dunce::canonicalize(&new).unwrap());
    assert_eq!(fs::read(&new).unwrap(), b"xone\r\ntwo\r\n");
    assert_eq!(fs::read(&old).unwrap(), b"one\r\ntwo\r\n");
    files.edit(second, &change(0..1, "")).unwrap();
    assert_eq!(files.save(second, false), Ok(Answer::Done));
    assert_eq!(fs::read(&new).unwrap(), b"one\r\ntwo\r\n");
}

/// The editor could not open such a file again.
#[test]
fn a_text_that_is_too_large_for_a_file_is_not_written() {
    let folder = TempDir::new().unwrap();
    let path = folder.path().join("a.txt");
    fs::write(&path, "one").unwrap();
    let text = "x".repeat(LONGEST_FILE as usize + 1);
    let saved = Files::default().save_as(None, path.to_str().unwrap(), &text, true);
    assert_eq!(saved, Err(system("The text is too large for a file")));
    assert_eq!(fs::read_to_string(&path).unwrap(), "one");
}

#[test]
fn another_file_is_overwritten_only_after_a_yes() {
    let folder = TempDir::new().unwrap();
    let path = folder.path().join("a.txt");
    fs::write(&path, "theirs").unwrap();
    let (mut files, name) = (Files::default(), path.to_str().unwrap());
    assert_eq!(files.save_as(None, name, "mine", false), Err(Problem::Exists));
    assert_eq!(fs::read_to_string(&path).unwrap(), "theirs");
    assert!(matches!(files.save_as(None, name, "mine", true), Ok(Answer::Opened { .. })));
    assert_eq!(fs::read_to_string(&path).unwrap(), "mine");
    assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 1);
}

#[test]
fn a_folder_and_an_open_file_are_no_place_for_a_text() {
    let folder = TempDir::new().unwrap();
    let (a, b) = (folder.path().join("a.txt"), folder.path().join("b.txt"));
    fs::write(&a, "a").unwrap();
    fs::write(&b, "b").unwrap();
    let (mut files, file) = opened(&a);
    files.open(b.to_str().unwrap()).unwrap();
    let there = dunce::canonicalize(folder.path()).unwrap();
    for (typed, problem) in [
        (folder.path().to_owned(), format!("{} is a folder", there.display())),
        (folder.path().join("new/"), format!("{} is a folder", there.join("new").display())),
        (folder.path().join("../").join(there.file_name().unwrap()).join("b.txt"), {
            "b.txt is already open".into()
        }),
    ] {
        let result = files.save_as(Some(file), typed.to_str().unwrap(), "x", true);
        assert_eq!(result, Err(system(&problem)));
    }
    assert_eq!(fs::read_to_string(&b).unwrap(), "b");
    assert!(!folder.path().join("new").exists());
}

#[test]
fn the_own_name_is_an_ordinary_save() {
    let folder = TempDir::new().unwrap();
    let path = folder.path().join("a.txt");
    fs::write(&path, "one").unwrap();
    let (mut files, file) = opened(&path);
    files.edit(file, &change(3..3, "!")).unwrap();
    let name = path.to_str().unwrap();
    assert_eq!(files.save_as(Some(file), name, "one!", false), Ok(Answer::Done));
    assert_eq!(fs::read_to_string(&path).unwrap(), "one!");
    fs::write(&path, "theirs").unwrap();
    assert_eq!(files.save_as(Some(file), name, "one!", false), Err(Problem::ChangedOnDisk));
}

#[cfg(unix)]
#[test]
fn a_new_folder_behind_a_link_has_one_path() {
    let folder = TempDir::new().unwrap();
    fs::create_dir(folder.path().join("real")).unwrap();
    std::os::unix::fs::symlink("real", folder.path().join("link")).unwrap();
    let path = folder.path().join("link/new/a.txt");
    let results = ask(vec![HELLO, open(&path), SAVE, open(&path)]);
    let path = |result: &Result<_, _>| match result {
        Ok(Answer::Opened { path, .. }) => String::clone(path),
        other => panic!("{other:?}"),
    };
    assert_eq!(path(&results[1]), path(&results[3]));
}

/// Opens a file, does something to it and moves it, and opens it again as the first window does.
fn moved(then: impl Fn(&Path)) -> (TempDir, PathBuf, Files, FileId, String) {
    let folder = TempDir::new().unwrap();
    let old = folder.path().join("a.txt");
    fs::write(&old, "a\r\n").unwrap();
    let mut files = Files::default();
    files.open(old.to_str().unwrap()).unwrap();
    then(&old);
    let path = folder.path().join("b.txt");
    let _ = fs::rename(&old, &path);
    let opened = files.reopen(FileId(0), path.to_str().unwrap()).unwrap();
    let Answer::Opened { file, text, .. } = opened else { panic!("{opened:?}") };
    files.edit(file, &Change::new(vec![Edit::new(0..0, "x")]).unwrap()).unwrap();
    (folder, path, files, file, text)
}

#[test]
fn a_moved_file_goes_on_as_before() {
    let (_folder, path, mut files, file, text) = moved(|_| {});
    assert_eq!((file, text.as_str()), (FileId(1), "a\n"));
    assert_eq!(files.save(file, false), Ok(Answer::Done));
    assert_eq!(fs::read(&path).unwrap(), b"xa\r\n");
}

#[test]
fn a_moved_file_does_not_replace_a_newer_text() {
    let (_folder, path, mut files, file, text) = moved(|old| fs::write(old, "newer").unwrap());
    assert_eq!(text, "a\n", "the window still has the text from before");
    assert_eq!(files.save(file, false), Err(Problem::ChangedOnDisk));
    assert_eq!(fs::read(&path).unwrap(), b"newer");
    assert_eq!(files.save(file, true), Ok(Answer::Done));
    assert_eq!(fs::read(&path).unwrap(), b"xa\r\n");
}

#[test]
fn a_moved_file_with_another_time_and_the_same_text_is_not_newer() {
    let (_folder, _, mut files, file, _) = moved(|old| {
        let time = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
        fs::File::options().write(true).open(old).unwrap().set_modified(time).unwrap();
    });
    assert_eq!(files.save(file, false), Ok(Answer::Done));
}

#[test]
fn a_file_that_is_gone_at_its_new_place_can_be_saved_there() {
    let (_folder, path, mut files, file, _) = moved(|old| fs::remove_file(old).unwrap());
    assert_eq!(files.save(file, false), Ok(Answer::Done));
    assert_eq!(fs::read(&path).unwrap(), b"xa\r\n");
}

#[cfg(unix)]
#[test]
fn a_save_keeps_the_rights_and_the_link() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let folder = TempDir::new().unwrap();
    let path = folder.path().join("run.sh");
    let link = folder.path().join("link.sh");
    fs::write(&path, "a").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o750)).unwrap();
    symlink(&path, &link).unwrap();
    ask(vec![HELLO, open(&link), edit(0..1, "b"), SAVE]);
    assert_eq!(fs::read_to_string(&path).unwrap(), "b");
    assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o750);
    assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
}

/// What a file has that belongs to it and not to its text, such as further rights.
#[cfg(target_os = "linux")]
#[test]
fn a_save_keeps_the_attributes() {
    use rustix::fs::{XattrFlags, getxattr, setxattr};
    // Not each file system for temporary files has attributes.
    let folder = TempDir::new_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let path = folder.path().join("a.txt");
    fs::write(&path, "a").unwrap();
    setxattr(&path, "user.note", b"mine", XattrFlags::empty()).unwrap();
    ask(vec![HELLO, open(&path), edit(0..1, "b"), SAVE]);
    assert_eq!(fs::read_to_string(&path).unwrap(), "b");
    let mut value = [0; 16];
    let length = getxattr(&path, "user.note", &mut value[..]).unwrap();
    assert_eq!(&value[..length], b"mine");
}

/// Tells something only for a user who is in more than one group.
#[cfg(unix)]
#[test]
fn a_save_keeps_the_group() {
    use std::os::unix::fs::{MetadataExt as _, chown};
    let folder = TempDir::new().unwrap();
    let path = folder.path().join("a.txt");
    fs::write(&path, "a").unwrap();
    let own = fs::metadata(&path).unwrap().gid();
    let groups = std::process::Command::new("id").arg("-G").output().unwrap().stdout;
    let groups = String::from_utf8(groups).unwrap();
    let mut others = groups.split_whitespace().map(|group| group.parse().unwrap());
    let Some(other) =
        others.find(|group| *group != own && chown(&path, None, Some(*group)).is_ok())
    else {
        return;
    };
    ask(vec![HELLO, open(&path), edit(0..1, "b"), SAVE]);
    assert_eq!(fs::read_to_string(&path).unwrap(), "b");
    assert_eq!(fs::metadata(&path).unwrap().gid(), other);
}

/// A hard link is another name of the same file.
#[cfg(unix)]
#[test]
fn a_save_changes_the_file_under_all_of_its_names() {
    let folder = TempDir::new().unwrap();
    let [path, other] = ["a.txt", "b.txt"].map(|name| folder.path().join(name));
    fs::write(&path, "one two three").unwrap();
    fs::hard_link(&path, &other).unwrap();
    let (mut files, id) = opened(&path);
    for (range, text, expected) in
        [(0..3, "1", "1 two three"), (0..1, "eleven", "eleven two three")]
    {
        files.edit(id, &change(range, text)).unwrap();
        assert_eq!(files.save(id, false), Ok(Answer::Done));
        assert_eq!([&path, &other].map(|path| fs::read_to_string(path).unwrap()), [expected; 2]);
    }
    assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 2);
}

#[cfg(unix)]
#[test]
fn a_file_in_a_folder_without_the_right_to_write_is_saved() {
    use std::os::unix::fs::PermissionsExt;

    let folder = TempDir::new().unwrap();
    let path = folder.path().join("a.txt");
    fs::write(&path, "one").unwrap();
    let (mut files, id) = opened(&path);
    files.edit(id, &change(0..0, "x")).unwrap();
    fs::set_permissions(folder.path(), fs::Permissions::from_mode(0o555)).unwrap();
    let saved = files.save(id, false);
    fs::set_permissions(folder.path(), fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(saved, Ok(Answer::Done));
    assert_eq!(fs::read_to_string(&path).unwrap(), "xone");
}

/// A program such as `rsync` can set the time of a file.
#[cfg(unix)]
#[test]
fn a_change_with_the_same_size_and_time_is_not_overwritten() {
    let folder = TempDir::new().unwrap();
    let path = folder.path().join("a.txt");
    fs::write(&path, "one").unwrap();
    let time = fs::metadata(&path).unwrap().modified().unwrap();
    let (mut files, id) = opened(&path);
    // The clock of a file system has steps of some milliseconds.
    std::thread::sleep(std::time::Duration::from_millis(50));
    fs::write(&path, "two").unwrap();
    fs::File::options().write(true).open(&path).unwrap().set_modified(time).unwrap();
    files.edit(id, &change(0..0, "x")).unwrap();
    assert_eq!(files.save(id, false), Err(Problem::ChangedOnDisk));
    assert_eq!(fs::read_to_string(&path).unwrap(), "two");
}

/// The window has only UTF-8 text for a path, so the path would be that of another file.
#[cfg(target_os = "linux")]
#[test]
fn a_file_with_a_name_that_is_not_utf8_does_not_open() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let folder = TempDir::new().unwrap();
    let odd = folder.path().join(OsStr::from_bytes(b"b\xffd"));
    fs::create_dir(&odd).unwrap();
    fs::write(odd.join("a.txt"), "one").unwrap();
    std::os::unix::fs::symlink(&odd, folder.path().join("link")).unwrap();
    let shown = folder.path().join("b\u{fffd}d");
    let mut files = Files::default();
    let refused = |path: &Path| system(&format!("The name of {} is not UTF-8", path.display()));
    for path in [shown.clone(), shown.join("a.txt"), folder.path().join("link/a.txt")] {
        let path = path.to_str().unwrap();
        assert_eq!(files.open(path), Err(refused(&shown)), "{path}");
        assert_eq!(files.save_as(None, path, "two", false), Err(refused(&shown)), "{path}");
    }
    assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 2);
    assert_eq!(fs::read_to_string(odd.join("a.txt")).unwrap(), "one");
    let new = folder.path().join("\u{fffd}.txt");
    assert!(files.open(new.to_str().unwrap()).is_ok(), "no file has this name");
}

#[test]
fn a_file_without_the_right_to_write_is_not_saved() {
    let folder = TempDir::new().unwrap();
    let path = folder.path().join("a.txt");
    fs::write(&path, "a").unwrap();
    let old = fs::metadata(&path).unwrap().permissions();
    let mut new = old.clone();
    new.set_readonly(true);
    fs::set_permissions(&path, new).unwrap();
    let results = ask(vec![HELLO, open(&path), edit(0..1, "b"), SAVE]);
    fs::set_permissions(&path, old).unwrap();
    assert!(matches!(&results[2], Err(Problem::System(_))), "{results:?}");
    assert_eq!(fs::read_to_string(&path).unwrap(), "a");
}

#[cfg(unix)]
#[test]
fn a_pipe_does_not_hold_the_host_up() {
    let folder = TempDir::new().unwrap();
    let path = folder.path().join("pipe");
    assert!(std::process::Command::new("mkfifo").arg(&path).status().unwrap().success());
    let (sender, results) = std::sync::mpsc::channel();
    std::thread::spawn(move || sender.send(ask(vec![HELLO, open(&path)])).unwrap());
    let results = results.recv_timeout(std::time::Duration::from_secs(20)).unwrap();
    assert!(matches!(&results[1], Err(Problem::System(_))));
}

#[cfg(unix)]
#[test]
fn a_new_file_behind_a_link_leaves_the_link() {
    use std::os::unix::fs::symlink;
    let folder = TempDir::new().unwrap();
    fs::create_dir(folder.path().join("real")).unwrap();
    let link = folder.path().join("link.txt");
    symlink("real/new.txt", &link).unwrap();
    ask(vec![HELLO, open(&link), edit(0..0, "a"), SAVE]);
    assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
    assert_eq!(fs::read_to_string(folder.path().join("real/new.txt")).unwrap(), "a");
}

#[cfg(unix)]
#[test]
fn a_new_file_in_a_linked_folder_keeps_its_path_after_the_save() {
    use std::os::unix::fs::symlink;
    let folder = TempDir::new().unwrap();
    fs::create_dir(folder.path().join("real")).unwrap();
    symlink("real", folder.path().join("link")).unwrap();
    let path = folder.path().join("link/new.txt");
    let results = ask(vec![HELLO, open(&path), SAVE, open(&path)]);
    let path = |result: &Result<_, _>| match result {
        Ok(Answer::Opened { path, .. }) => String::clone(path),
        other => panic!("{other:?}"),
    };
    assert_eq!(path(&results[1]), path(&results[3]));
}

#[cfg(target_os = "linux")]
#[test]
fn a_look_at_a_file_is_no_write_for_other_programs() {
    use rustix::fs::inotify::{self, CreateFlags, WatchFlags};
    let folder = TempDir::new().unwrap();
    let path = folder.path().join("a.txt");
    fs::write(&path, "one").unwrap();
    let mut files = Files::default();
    let Ok(Answer::Opened { file, .. }) = files.open(path.to_str().unwrap()) else {
        panic!("the file did not open");
    };
    let writes = inotify::init(CreateFlags::NONBLOCK).unwrap();
    inotify::add_watch(&writes, &path, WatchFlags::CLOSE_WRITE).unwrap();
    assert!(files.kept(file).is_some());
    let told = rustix::io::read(&writes, &mut [0; 256]);
    assert_eq!(told, Err(rustix::io::Errno::AGAIN));
}
