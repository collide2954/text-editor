#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use tempfile::TempDir;
use text_editor_host::{Files, serve};
use text_editor_protocol::{
    Answer, Call, FileId, FromHost, LONGEST_FRAME, Problem, Reply, Request, VERSION, read, write,
};
use text_editor_text::{Change, Edit};

const HELLO: Call = Call::Hello { version: VERSION };

fn ask(calls: Vec<Call>) -> Vec<Result<Answer, Problem>> {
    let mut input = Vec::new();
    for (id, call) in (0..).zip(calls) {
        write(&mut input, &Request { id, call }).unwrap();
    }
    let mut output = Vec::new();
    serve(Path::new("no data"), &mut input.as_slice(), &mut output).unwrap();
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
fn a_change_outside_the_text_is_refused() {
    let folder = TempDir::new().unwrap();
    let path = folder.path().join("a.txt");
    fs::write(&path, "abc").unwrap();
    let results = ask(vec![HELLO, open(&path), edit(2..9, "x"), SAVE]);
    assert_eq!(results[2], Err(Problem::BadChange));
    assert_eq!(fs::read_to_string(&path).unwrap(), "abc");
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
