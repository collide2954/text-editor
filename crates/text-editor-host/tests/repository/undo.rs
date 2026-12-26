//! The return of discarded changes.

use std::fs;
use std::path::Path;

use text_editor_protocol::{Answer, Area, Call, ChosenPart, Discard, GitStep, Problem, StageAct};

use super::{Session, run, write_program};

use Area::{Staged, Unstaged, Untracked};
use GitStep::{LastDiscard, UndoDiscard};

impl Session {
    /// Discards a file as a whole, or the lines with these texts, and returns the ID.
    fn throw(&mut self, area: Area, path: &str, wanted: Option<&[&str]>) -> String {
        let file = self.file(area, path);
        let lines = wanted.map(|wanted| super::indexes(&file, wanted));
        self.throw_all(vec![ChosenPart { area, path: path.into(), id: file.id, lines }])
    }

    fn throw_all(&mut self, parts: Vec<ChosenPart>) -> String {
        let call = Call::Arrange { folder: self.folder(), act: StageAct::Discard, parts };
        let answer = self.ask(call);
        let Ok(Answer::Discarded { id }) = answer else { panic!("{answer:?}") };
        id
    }

    pub fn last(&mut self) -> Option<Discard> {
        let answer = self.ask(Call::Git { folder: self.folder(), step: LastDiscard });
        let Ok(Answer::LastDiscard(last)) = answer else { panic!("{answer:?}") };
        last
    }

    /// Brings the last discard back, and returns the names of its files or the reason why not.
    pub fn undo(&mut self) -> Result<Vec<String>, String> {
        let id = self.last().unwrap().id;
        match self.ask(Call::Git { folder: self.folder(), step: UndoDiscard { id } }) {
            Ok(Answer::Restored { paths }) => Ok(paths),
            Err(Problem::System(text)) => Err(text),
            Err(Problem::GitFailed { reason, output, is_clear: false }) => {
                // The place of the old text has a line of its own, because a message would cut it off.
                let place = output.lines().last().unwrap();
                assert!(Path::new(place).is_file() && !reason.contains(".patch"), "{output}");
                Err(reason)
            }
            other => panic!("{other:?}"),
        }
    }

    /// Deletes the discarded files in the recycle bin, which has another place on each system.
    fn empty_bin(&self) {
        let mut count = 0;
        for text in self.discarded() {
            let places = text.lines().filter_map(|line| line.strip_prefix("In the recycle bin: "));
            for place in places {
                let place: serde_json::Value = serde_json::from_str(place).unwrap();
                let held = Path::new(place["held"].as_str().unwrap());
                if held.exists() {
                    let is_folder = held.is_dir();
                    if is_folder { fs::remove_dir_all(held) } else { fs::remove_file(held) }
                        .unwrap();
                    count += 1;
                }
            }
        }
        assert_eq!(count, 1);
    }

    /// The state of all files and the content of some of them, on the disk and in the index.
    fn all(&self, names: &[&str]) -> (String, String, Vec<Option<Vec<u8>>>) {
        let texts = names.iter().map(|name| fs::read(self.path(name)).ok()).collect();
        (self.status(), self.git(&["diff", "--cached", "--binary"]), texts)
    }
}

#[test]
fn a_discard_comes_back_as_it_was() {
    let mut session = Session::new(&[
        ("a", "1\n2\n3\n4\n5\n6\n7\n8\n9\n"),
        ("gone", "1\n"),
        ("old name", "a\nb\nc\nd\n"),
        ("windows", "1\r\n2\r\n3\r\n"),
        ("no end", "1\n2"),
    ]);
    session.write("picture", b"\0\x01\x02");
    session.commit(&[]);
    session.write("a", "one\n2\n3\n4\n5\n6\n7\n8\nnine\n");
    session.write("windows", "1\r\ntwo\r\n3\r\n");
    session.write("no end", "1\ntwo");
    session.write("picture", b"\0\x03");
    session.write("é ü", "new\r\nwith two\nkinds of ends");
    fs::remove_file(session.path("gone")).unwrap();
    let names = ["a", "gone", "windows", "no end", "picture", "é ü"];
    let before = session.all(&names);
    for (area, path) in [
        (Unstaged, "a"),
        (Unstaged, "gone"),
        (Unstaged, "windows"),
        (Unstaged, "no end"),
        (Unstaged, "picture"),
        (Untracked, "é ü"),
    ] {
        session.throw(area, path, None);
        assert_ne!(session.all(&names), before, "{path}");
        assert_eq!(session.undo(), Ok(vec![path.to_owned()]));
        assert_eq!(session.all(&names), before, "{path}");
    }
    session.throw(Unstaged, "a", Some(&["-9", "+nine"]));
    session.undo().unwrap();
    session.throw(Unstaged, "windows", Some(&["+two"]));
    session.undo().unwrap();
    assert_eq!(session.all(&names), before);
    assert_eq!(session.last(), None);
}

#[test]
fn a_staged_discard_comes_back_into_the_index_too() {
    let mut session = Session::new(&[
        ("a", "1\n2\n3\n4\n5\n6\n7\n8\n9\n"),
        ("gone", "1\n"),
        ("old name", "a\nb\nc\nd\n"),
    ]);
    session.write("a", "one\n2\n3\n4\n5\n6\n7\n8\nnine\n");
    session.write("new", "another text\n");
    session.git(&["add", "a", "new"]);
    session.git(&["rm", "--quiet", "gone"]);
    session.git(&["mv", "old name", "new name"]);
    let names = ["a", "gone", "old name", "new name", "new"];
    let before = session.all(&names);
    for path in ["a", "gone", "new name", "new"] {
        session.throw(Staged, path, None);
        assert_ne!(session.all(&names), before, "{path}");
        assert_eq!(session.undo(), Ok(vec![path.to_owned()]));
        assert_eq!(session.all(&names), before, "{path}");
    }
    session.throw(Staged, "a", Some(&["-1", "+one"]));
    session.undo().unwrap();
    assert_eq!(session.all(&names), before);
    // The other changes of the file stay unstaged.
    session.throw(Staged, "a", None);
    session.write("a", "1\n2\n3\n4\nfive\n6\n7\n8\n9\n");
    session.undo().unwrap();
    assert_eq!(session.read("a"), "one\n2\n3\n4\nfive\n6\n7\n8\nnine\n");
    assert_eq!(session.staged("a"), "one\n2\n3\n4\n5\n6\n7\n8\nnine\n");
}

#[test]
fn the_undo_never_overwrites_a_newer_text() {
    let mut session = Session::new(&[("a", "1\n2\n3\n"), ("b", "1\n"), ("gone", "1\n")]);
    session.write("a", "1\ntwo\n3\n");
    session.write("b", "one\n");
    let ids = session.look(&[]).files.into_iter().map(|file| (file.path, file.id));
    let part = |(path, id)| ChosenPart { area: Unstaged, path, id, lines: None };
    session.throw_all(ids.map(part).collect());
    session.write("a", "1\nmine\n3\n");
    // The change of the other file would fit, but both come back or none.
    let reason = session.undo().unwrap_err();
    assert_eq!(reason, "a is different now, so the old text does not fit");
    assert_eq!((session.read("a").as_str(), session.read("b").as_str()), ("1\nmine\n3\n", "1\n"));
    session.write("a", "1\n2\n3\n");
    assert_eq!(session.undo(), Ok(vec!["a".into(), "b".into()]));
    session.git(&["checkout", "--quiet", "--", "."]);

    session.write("new", "old text\n");
    session.throw(Untracked, "new", None);
    session.write("new", "newer text\n");
    let reason = session.undo().unwrap_err();
    assert!(reason.starts_with("new exists again"), "{reason}");
    assert_eq!(session.read("new"), "newer text\n");
    fs::remove_file(session.path("new")).unwrap();
    session.undo().unwrap();
    assert_eq!(session.read("new"), "old text\n");

    fs::remove_file(session.path("gone")).unwrap();
    session.throw(Unstaged, "gone", None);
    session.write("gone", "1\n2\n");
    let reason = session.undo().unwrap_err();
    assert!(reason.starts_with("gone is different now"), "{reason}");
    assert_eq!(session.read("gone"), "1\n2\n");
    // The reason stays the same as long as the user does nothing about it.
    assert_eq!(session.undo(), Err(reason));

    // A staged change does not fit if only the index is another one.
    session.git(&["reset", "--hard", "--quiet"]);
    session.write("a", "1\ntwo\n3\n");
    session.git(&["add", "a"]);
    session.throw(Staged, "a", None);
    session.write("a", "1\nmine\n3\n");
    session.git(&["add", "a"]);
    session.write("a", "1\n2\n3\n");
    assert!(session.undo().unwrap_err().starts_with("a is different now"));
    assert_eq!(
        (session.read("a").as_str(), session.staged("a").as_str()),
        ("1\n2\n3\n", "1\nmine\n3\n")
    );
}

#[test]
fn a_new_folder_comes_back_from_the_recycle_bin() {
    let mut session = Session::new(&[("a", "1\n")]);
    session.write("folder/one", "1\n");
    session.write("folder/deep/two", "2\n");
    session.throw(Untracked, "folder", None);
    assert_eq!(session.last().unwrap().paths, ["folder/"]);
    assert_eq!(session.undo(), Ok(vec!["folder/".into()]));
    assert_eq!(session.read("folder/deep/two"), "2\n");
    session.throw(Untracked, "folder", None);
    session.empty_bin();
    assert_eq!(session.undo().unwrap_err(), "folder is no longer in the recycle bin");
}

/// The recycle bin can be empty, but the patch still has the text.
#[test]
fn a_new_file_comes_back_from_the_patch_too() {
    let mut session = Session::new(&[("a", "1\n")]);
    session.write("deep/new", "1\n2");
    session.commit(&[]);
    session.write("deep/other", b"\0\x01");
    session.throw(Untracked, "deep/other", None);
    session.empty_bin();
    assert_eq!(session.undo(), Ok(vec!["deep/other".into()]));
    assert_eq!(fs::read(session.path("deep/other")).unwrap(), b"\0\x01");
    // The folder of the file is gone.
    session.throw(Untracked, "deep/other", None);
    fs::remove_dir_all(session.path("deep")).unwrap();
    session.undo().unwrap();
    assert_eq!(fs::read(session.path("deep/other")).unwrap(), b"\0\x01");
}

/// Such as the filter for a notebook, which takes the results out of the version in Git.
#[test]
fn a_text_that_a_filter_hides_comes_back_too() {
    let settings = tempfile::NamedTempFile::new().unwrap();
    let filter = "[filter \"f\"]\n\tclean = grep -v result || true\n\tsmudge = cat\n";
    fs::write(settings.path(), filter).unwrap();
    let mut host = std::process::Command::new(super::shared::HOST);
    host.env("GIT_CONFIG_GLOBAL", settings.path());
    let mut session = Session::with(host);
    session.ask(super::shared::trust(session.folder.path())).unwrap();
    session.git(&["config", "filter.f.clean", "grep -v result || true"]);
    session.git(&["config", "filter.f.smudge", "cat"]);
    session.commit(&[(".gitattributes", "*.nb filter=f\n"), ("a.nb", "code\n"), ("b", "1\n")]);
    let (old, new) = ("code\nresult of a day\nmore\n", "code\nnewer result\n");
    session.write("a.nb", old);
    session.throw(Unstaged, "a.nb", None);
    assert_eq!(session.read("a.nb"), "code\n");
    assert_eq!(session.undo(), Ok(vec!["a.nb".into()]));
    assert_eq!(session.read("a.nb"), old);

    // The patch would delete the newer result too.
    session.throw(Unstaged, "a.nb", None);
    session.write("a.nb", new);
    let reason = session.undo().unwrap_err();
    assert_eq!(reason, "a.nb is different now, so the old text does not fit");
    assert_eq!(session.read("a.nb"), new);
    session.write("a.nb", "code\n");
    session.undo().unwrap();
    assert_eq!(session.read("a.nb"), old);

    session.git(&["add", "a.nb"]);
    let staged = session.staged("a.nb");
    session.throw(Staged, "a.nb", None);
    assert_eq!(session.undo(), Ok(vec!["a.nb".into()]));
    assert_eq!((session.read("a.nb").as_str(), session.staged("a.nb")), (old, staged));

    session.git(&["reset", "--quiet"]);
    session.git(&["mv", "a.nb", "c.nb"]);
    session.write("c.nb", "code\nresult of a week\n");
    session.throw(Staged, "c.nb", None);
    assert_eq!((session.read("a.nb").as_str(), session.path("c.nb").exists()), ("code\n", false));
    assert_eq!(session.undo(), Ok(vec!["c.nb".into()]));
    let back = (session.read("c.nb"), session.path("a.nb").exists());
    assert_eq!(back, ("code\nresult of a week\n".into(), false));
}

#[test]
fn line_ends_come_back_as_they_were() {
    for (setting, old) in [("true", "1\nnew\n3\n"), ("true", "1\r\nnew\n"), ("input", "1\r\nnew\n")]
    {
        let mut session = Session::new(&[("a", "1\n2\n3\n")]);
        session.git(&["config", "core.autocrlf", setting]);
        session.write("a", old);
        session.throw(Unstaged, "a", None);
        assert_ne!(session.read("a"), old);
        session.undo().unwrap();
        assert_eq!(session.read("a"), old, "{setting}");
    }
}

#[cfg(unix)]
#[test]
fn a_file_comes_back_with_its_permissions() {
    use std::os::unix::fs::PermissionsExt;

    let mut session = Session::new(&[("a", "1\n")]);
    session.write("a", "2\n");
    fs::set_permissions(session.path("a"), fs::Permissions::from_mode(0o700)).unwrap();
    session.throw(Unstaged, "a", None);
    session.undo().unwrap();
    let mode = fs::metadata(session.path("a")).unwrap().permissions().mode();
    assert_eq!((mode & 0o777, session.read("a").as_str()), (0o700, "2\n"));
}

#[test]
fn the_last_discard_of_the_repository_comes_first() {
    let mut session = Session::new(&[("a", "1\n"), ("b", "1\n")]);
    assert_eq!(session.last(), None);
    for name in ["a", "b"] {
        session.write(name, "2\n");
        session.throw(Unstaged, name, None);
    }
    let last = session.last().unwrap();
    assert_eq!(last.paths, ["b"]);
    assert!(last.age < 60, "{last:?}");
    assert_eq!(session.undo(), Ok(vec!["b".into()]));
    assert_eq!(session.last().unwrap().paths, ["a"]);
    // Another repository has its own discards.
    let other = tempfile::tempdir().unwrap();
    run(other.path(), &["init", "--quiet"]);
    let folder = other.path().to_str().unwrap().to_owned();
    assert_eq!(session.ask(Call::Git { folder, step: LastDiscard }), Ok(Answer::LastDiscard(None)));
    // The text stays for its 30 days, also after it is back.
    let kept = fs::read_dir(session.data.path().join("discarded")).unwrap();
    assert_eq!(kept.count(), 2);
    for id in ["../a", "1", "-", ""] {
        let call = Call::Git { folder: session.folder(), step: UndoDiscard { id: id.into() } };
        assert_eq!(session.ask(call), Err(Problem::BadChange), "{id}");
    }
    let call = Call::Git { folder: session.folder(), step: UndoDiscard { id: "1-1".into() } };
    assert!(matches!(session.ask(call), Err(Problem::System(_))));
}

#[test]
fn an_undo_needs_trust_because_a_filter_can_run() {
    let mut session = Session::without_trust();
    session.commit(&[("a", "1\n")]);
    write_program(&session.path("filter.sh"), "#!/bin/sh\ntouch ran\ncat\n");
    let discarded = session.data.path().join("discarded");
    fs::create_dir_all(&discarded).unwrap();
    let folder = dunce::canonicalize(session.folder.path()).unwrap();
    let patch = "diff --git a/a b/a\n--- a/a\n+++ b/a\n@@ -1 +1 @@\n-1\n+2\n";
    let text = format!("Discarded in {}\n\n{patch}", folder.display());
    fs::write(discarded.join("9999999999-1.patch"), text).unwrap();
    session.git(&["config", "filter.own.clean", "./filter.sh"]);
    session.write(".gitattributes", "a filter=own\n");
    let last = session.last().unwrap();
    assert_eq!(last.paths, ["a"]);
    let undo = Call::Git { folder: session.folder(), step: UndoDiscard { id: last.id } };
    assert!(matches!(session.ask(undo), Err(Problem::NotTrusted { .. })));
    assert_eq!((session.read("a").as_str(), session.path("ran").exists()), ("1\n", false));
}
