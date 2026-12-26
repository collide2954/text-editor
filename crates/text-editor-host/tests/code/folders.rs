//! Tests of the folders of a plugin in the downloads folder.

use std::fs;

use super::network::{DONE, started};
use super::wait_for_exit;

#[test]
fn a_folder_needs_the_right_for_downloads() {
    let data = tempfile::tempdir().unwrap();
    let downloads = data.path().join("Downloads");
    let variables = [("TEXT_EDITOR_DOWNLOADS", downloads.as_path())];
    let window = started(data.path(), &["network"], &variables);
    for command in ["create one", "open one", "put 1 0 one", "sync 1", "remove 1"] {
        assert_eq!(window.ask(command), "Err(NotAllowed)", "{command}");
    }
    assert!(!downloads.exists());
    window.stop();
}

#[test]
fn a_folder_continues_after_a_restart_of_its_plugin() {
    let data = tempfile::tempdir().unwrap();
    let downloads = data.path().join("Downloads");
    let variables = [("TEXT_EDITOR_DOWNLOADS", downloads.as_path())];
    fs::create_dir_all(downloads.join("other")).unwrap();
    fs::write(downloads.join("other/a"), "not for the plugin").unwrap();

    let window = started(data.path(), &["downloads"], &variables);
    let new = "[(None, false), (None, false)]";
    assert_eq!(window.ask("create ../../one"), format!("one {new}"));
    let outside = "The plugin wrote outside of a file";
    for (command, said) in [
        ("put 1 3 def", DONE),
        ("put 1 0 abc", DONE),
        ("put 1 8 abc", outside),
        ("put 2 0 end", DONE),
        ("sync 1", DONE),
    ] {
        assert_eq!(window.ask(command), said, "{command}");
    }
    let path = downloads.join("one").join("c.txt");
    assert_eq!(window.ask("finish 2"), format!("Ok(Finished({:?}))", path.to_str().unwrap()));
    assert_eq!(window.ask("create one"), format!("one (2) {new}"));
    for other in ["other", "missing", "../other", "..", ".", ""] {
        let said = window.ask(&format!("open {other}"));
        assert!(said.ends_with("does not belong to the plugin"), "{other}: {said}");
    }
    window.stop();
    wait_for_exit(data.path());

    let window = started(data.path(), &["downloads"], &variables);
    assert_eq!(window.ask("open one"), "one [(Some(6), false), (Some(3), true)]");
    assert_eq!(window.ask("open one"), "one is already open");
    assert_eq!(fs::read(downloads.join("one/a/b.txt.part")).unwrap(), b"abcdef");
    assert_eq!(fs::read(path).unwrap(), b"end");
    fs::write(downloads.join("one/a/own.txt"), "from the user").unwrap();
    assert_eq!(window.ask("remove 1"), DONE);
    assert_eq!(window.ask("put 1 0 abc"), "Err(NotAllowed)");
    let left: Vec<_> = fs::read_dir(downloads.join("one")).unwrap().collect();
    assert_eq!(left.len(), 1);
    assert_eq!(fs::read(downloads.join("one/a/own.txt")).unwrap(), b"from the user");
    window.stop();
}
