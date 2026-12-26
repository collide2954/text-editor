//! Staging, unstaging and discarding, by file and by line.

use std::fs;
use std::path::Path;

use text_editor_protocol::{
    Answer, Area, Call, ChangeState, ChangedFile, ChosenPart, Problem, StageAct,
};

use super::{Session, indexes, lines, run, shared, write_program};

use Area::{Staged, Unstaged, Untracked};
use StageAct::{Discard, Stage, Unstage};

impl Session {
    fn arrange(&mut self, act: StageAct, parts: Vec<ChosenPart>) -> Result<(), Problem> {
        let answer = self.ask(Call::Arrange { folder: self.folder(), act, parts })?;
        let is_discard = matches!(answer, Answer::Discarded { .. });
        assert!(is_discard || answer == Answer::Done, "{answer:?}");
        assert_eq!(is_discard, act == Discard);
        Ok(())
    }

    /// Runs an act on a file whose diff the window does not show.
    fn whole(&mut self, act: StageAct, area: Area, path: &str) -> Result<(), Problem> {
        let files = self.look(&[]).files;
        let file = files.iter().find(|file| (file.area, &*file.path) == (area, path)).unwrap();
        self.arrange(act, vec![ChosenPart { area, path: path.into(), id: file.id, lines: None }])
    }

    /// Runs an act on the lines with these texts.
    fn part(
        &mut self,
        act: StageAct,
        area: Area,
        path: &str,
        wanted: &[&str],
    ) -> Result<(), Problem> {
        let file = self.file(area, path);
        let lines = Some(indexes(&file, wanted));
        self.arrange(act, vec![ChosenPart { area, path: path.into(), id: file.id, lines }])
    }

    /// The patches of the discarded changes, one after the other.
    pub fn discarded(&self) -> Vec<String> {
        let files = fs::read_dir(self.data.path().join("discarded")).into_iter().flatten();
        let mut files: Vec<_> = files.map(|file| file.unwrap().path()).collect();
        files.sort();
        files.iter().map(|file| fs::read_to_string(file).unwrap()).collect()
    }

    /// The names in the recycle bin.
    fn bin(&self) -> Vec<String> {
        let folder = if cfg!(windows) { "bin" } else { "bin/files" };
        let files = fs::read_dir(self.data.path().join(folder)).into_iter().flatten();
        let mut names: Vec<_> = files.filter_map(|file| name_in_bin(&file.unwrap())).collect();
        names.sort();
        names
    }

    /// Applies the last discarded change again.
    fn bring_back(&self) {
        let patch = self.data.path().join("last.patch");
        fs::write(&patch, self.discarded().last().unwrap()).unwrap();
        self.git(&["apply", patch.to_str().unwrap()]);
    }
}

/// Returns the original name of an entry in the recycle bin. On Windows, only the metadata file `$I…`
/// contains it, in the last part of a path in UTF-16.
fn name_in_bin(entry: &fs::DirEntry) -> Option<String> {
    let name = entry.file_name().into_string().unwrap();
    if !cfg!(windows) {
        return Some(name);
    }
    let note = name.starts_with("$I").then(|| fs::read(entry.path()).unwrap())?;
    let path: Vec<_> =
        note[28..].chunks(2).map(|pair| u16::from_le_bytes([pair[0], pair[1]])).collect();
    let path = String::from_utf16(&path).unwrap();
    path.trim_end_matches('\0').rsplit('\\').next().map(str::to_owned)
}

fn said(result: Result<(), Problem>) -> String {
    match result {
        Err(Problem::System(text)) => text,
        other => panic!("{other:?}"),
    }
}

#[test]
fn whole_files_go_into_the_index_and_back() {
    let mut session = Session::new(&[("a b", "1\n"), ("gone", "0\n"), ("[ab]", "1\n")]);
    session.write("a b", "2\n");
    session.write("[ab]", "2\n");
    session.write("ü\u{1f600}", "1\n");
    session.write("folder/one", "1\n");
    session.write("folder/two", "1\n");
    fs::remove_file(session.path("gone")).unwrap();
    session.whole(Stage, Unstaged, "[ab]").unwrap();
    assert_eq!(session.staged("[ab]"), "2\n");
    assert_eq!(session.staged("a b"), "1\n");
    for (area, path) in [(Unstaged, "a b"), (Unstaged, "gone"), (Untracked, "folder")] {
        session.whole(Stage, area, path).unwrap();
    }
    let files = session.look(&[]).files;
    let new = files.iter().find(|file| file.area == Untracked).unwrap();
    assert_eq!(new.path, "ü\u{1f600}");
    session.whole(Stage, Untracked, "ü\u{1f600}").unwrap();
    let all = "M  [ab]\nM  \"a b\"\nA  folder/one\nA  folder/two\nD  gone\nA  ü\u{1f600}";
    assert_eq!(session.status(), all);
    let files = session.look(&[]).files;
    let part = |path: String, id| ChosenPart { area: Staged, path, id, lines: None };
    let parts = files.into_iter().map(|file| part(file.path, file.id)).collect();
    session.arrange(Unstage, parts).unwrap();
    assert_eq!(session.status(), " M [ab]\n M \"a b\"\n D gone\n?? folder/\n?? ü\u{1f600}");
}

#[test]
fn single_lines_go_into_the_index_and_back() {
    let old = "1\n2\n3\n4\n5\n6\n7\n8\n9\n10\n11\n12\n";
    let new = "0\n1\ntwo\n3\n4\n5\n6\n7\n8\n9\n10\neleven\n12\n";
    let mut session = Session::new(&[("a", old)]);
    session.write("a", new);
    session.part(Stage, Unstaged, "a", &["+two"]).unwrap();
    assert_eq!(session.staged("a"), "1\n2\ntwo\n3\n4\n5\n6\n7\n8\n9\n10\n11\n12\n");
    session.part(Stage, Unstaged, "a", &["+0", "-11", "+eleven"]).unwrap();
    session.part(Stage, Unstaged, "a", &["-2"]).unwrap();
    assert_eq!((session.staged("a").as_str(), session.status().as_str()), (new, "M  a"));
    session.part(Unstage, Staged, "a", &["+eleven"]).unwrap();
    assert_eq!(session.staged("a"), "0\n1\ntwo\n3\n4\n5\n6\n7\n8\n9\n10\n12\n");
    session.part(Unstage, Staged, "a", &["-2", "+two", "-11"]).unwrap();
    assert_eq!(session.staged("a"), format!("0\n{old}"));
    assert_eq!(session.read("a"), new);
}

#[test]
fn a_file_without_a_last_line_break_keeps_its_end() {
    let mut session = Session::new(&[("a", "1\n2"), ("b", "1\n2\n")]);
    session.write("a", "1\n2\n3");
    session.write("b", "1\n2");
    session.part(Stage, Unstaged, "a", &["+3"]).unwrap();
    // The new line needs a line break before it.
    assert_eq!(session.staged("a"), "1\n2\n3");
    session.part(Stage, Unstaged, "b", &["-2"]).unwrap();
    assert_eq!(session.staged("b"), "1\n");
    session.part(Stage, Unstaged, "b", &["+2"]).unwrap();
    assert_eq!((session.staged("b").as_str(), session.status().as_str()), ("1\n2", "M  a\nM  b"));
    session.part(Unstage, Staged, "b", &["-2"]).unwrap();
    assert_eq!(session.staged("b"), "1\n2\n2");
}

#[test]
fn line_breaks_of_windows_stay_as_they_are() {
    let mut session = Session::new(&[("a", "1\r\n2\r\n3\r\n"), ("b", "1\n2\n")]);
    session.write("a", "1\r\ntwo\r\nthree\r\n");
    session.part(Stage, Unstaged, "a", &["-2", "+two"]).unwrap();
    assert_eq!(session.staged("a"), "1\r\ntwo\r\n3\r\n");
    session.part(Discard, Unstaged, "a", &["-3", "+three"]).unwrap();
    assert_eq!(session.read("a"), "1\r\ntwo\r\n3\r\n");
    // One changed line end in the middle of others.
    session.write("b", "1\r\n2\n");
    session.part(Stage, Unstaged, "b", &["-1", "+1^M"]).unwrap();
    assert_eq!(session.staged("b"), "1\r\n2\n");
}

/// Git then keeps `\n` in the index and writes `\r\n` to the disk.
#[test]
fn converted_line_breaks_stay_as_they_are() {
    let mut session = Session::empty();
    session.git(&["config", "core.autocrlf", "true"]);
    session.commit(&[("a", "1\r\n2\r\n3\r\n")]);
    session.write("a", "0\r\n1\r\n2\r\nthree\r\n");
    session.write("new", "1\r\n2\r\n");
    session.part(Stage, Unstaged, "a", &["+0"]).unwrap();
    assert_eq!(session.staged("a"), "0\n1\n2\n3\n");
    session.part(Discard, Unstaged, "a", &["-3", "+three"]).unwrap();
    assert_eq!(session.read("a"), "0\r\n1\r\n2\r\n3\r\n");
    session.part(Discard, Staged, "a", &["+0"]).unwrap();
    assert_eq!(session.read("a"), "1\r\n2\r\n3\r\n");
    session.part(Stage, Untracked, "new", &["+1"]).unwrap();
    assert_eq!((session.staged("new").as_str(), session.status().as_str()), ("1\n", "AM new"));
}

#[test]
fn a_part_of_a_new_or_a_deleted_file_can_go_alone() {
    let mut session = Session::new(&[("gone", "1\n2\n3\n")]);
    write_program(&session.path("new file"), "1\n2\n3\n");
    fs::remove_file(session.path("gone")).unwrap();
    session.part(Stage, Untracked, "new file", &["+2"]).unwrap();
    session.part(Stage, Unstaged, "gone", &["-1"]).unwrap();
    assert_eq!(
        (session.staged("new file"), session.staged("gone")),
        ("2\n".into(), "2\n3\n".into())
    );
    assert_eq!(session.status(), "MD gone\nAM \"new file\"");
    #[cfg(unix)]
    assert!(session.git(&["ls-files", "--stage", "new file"]).starts_with("100755 "));
    session.part(Stage, Unstaged, "new file", &["+1", "+3"]).unwrap();
    session.part(Unstage, Staged, "new file", &["+2", "+3"]).unwrap();
    assert_eq!(session.staged("new file"), "1\n");
    // The whole rest is the file itself.
    session.part(Unstage, Staged, "new file", &["+1"]).unwrap();
    session.part(Stage, Unstaged, "gone", &["-2", "-3"]).unwrap();
    assert_eq!(session.status(), "D  gone\n?? \"new file\"");
    session.part(Unstage, Staged, "gone", &["-2"]).unwrap();
    assert_eq!((session.staged("gone").as_str(), session.path("gone").exists()), ("2\n", false));
}

#[test]
fn a_repository_without_a_commit_has_all_steps() {
    let mut session = Session::empty();
    session.write("a", "1\n2\n");
    session.whole(Stage, Untracked, "a").unwrap();
    session.part(Unstage, Staged, "a", &["+2"]).unwrap();
    assert_eq!((session.staged("a").as_str(), session.status().as_str()), ("1\n", "AM a"));
    session.whole(Stage, Unstaged, "a").unwrap();
    session.whole(Unstage, Staged, "a").unwrap();
    assert_eq!(session.status(), "?? a");
    session.whole(Stage, Untracked, "a").unwrap();
    session.whole(Discard, Staged, "a").unwrap();
    assert_eq!(session.status(), "");
    assert_eq!(session.bin(), ["a"]);
}

#[test]
fn a_renamed_file_moves_with_both_names() {
    let mut session = Session::new(&[("old name", "1\n2\n3\n4\n5\n6\n")]);
    session.git(&["mv", "old name", "new name"]);
    session.write("new name", "1\n2\n3\n4\n5\nsix\n");
    session.git(&["add", "new name"]);
    let file = session.file(Staged, "new name");
    assert_eq!(file.state, ChangeState::Renamed { from: "old name".into() });
    assert_eq!(lines(&file)[3..], ["-6", "+six"]);
    session.part(Unstage, Staged, "new name", &["-6", "+six"]).unwrap();
    assert_eq!(session.staged("new name"), "1\n2\n3\n4\n5\n6\n");
    session.whole(Unstage, Staged, "new name").unwrap();
    assert_eq!(session.status(), " D \"old name\"\n?? \"new name\"");
    session.git(&["add", "--all"]);
    session.whole(Discard, Staged, "new name").unwrap();
    assert_eq!(session.status(), "");
    assert_eq!(session.bin(), ["new name"]);
    assert_eq!(session.read("old name"), "1\n2\n3\n4\n5\n6\n");
}

#[test]
fn a_binary_file_moves_only_as_a_whole() {
    let mut session = Session::new(&[("a", "\0\n1\n")]);
    session.write("a", "\0\n2\n");
    let file = session.file(Unstaged, "a");
    let part = |lines| ChosenPart { area: Unstaged, path: "a".into(), id: file.id, lines };
    assert_eq!(session.arrange(Stage, vec![part(Some(vec![0]))]), Err(Problem::BadChange));
    session.arrange(Stage, vec![part(None)]).unwrap();
    assert_eq!(session.staged("a"), "\0\n2\n");
    session.whole(Unstage, Staged, "a").unwrap();
    session.whole(Discard, Unstaged, "a").unwrap();
    assert_eq!((session.read("a").as_str(), session.status().as_str()), ("\0\n1\n", ""));
    session.bring_back();
    assert_eq!(session.read("a"), "\0\n2\n");
}

#[cfg(unix)]
#[test]
fn a_new_mode_is_not_a_part_of_the_lines() {
    let mut session = Session::new(&[("a", "1\n"), ("b", "1\n")]);
    for name in ["a", "b"] {
        write_program(&session.path(name), "2\n");
    }
    let mode = |session: &Session, name: &str| {
        session.git(&["ls-files", "--stage", name]).split(' ').next().unwrap().to_owned()
    };
    session.part(Stage, Unstaged, "a", &["-1", "+2"]).unwrap();
    assert_eq!((mode(&session, "a"), session.staged("a")), ("100644".into(), "2\n".into()));
    let rest = session.file(Unstaged, "a");
    let notes = ["The mode changes from 100644 to 100755"];
    assert_eq!(
        (rest.diff.unwrap().notes, rest.state),
        (notes.map(Into::into).into(), ChangeState::Modified)
    );
    for name in ["a", "b"] {
        session.whole(Stage, Unstaged, name).unwrap();
        assert_eq!(mode(&session, name), "100755");
    }
    session.whole(Discard, Staged, "b").unwrap();
    assert_eq!((mode(&session, "b"), session.read("b")), ("100644".into(), "1\n".into()));
    assert_eq!(session.status(), "M  a");
}

#[test]
fn a_submodule_moves_only_as_a_whole() {
    let mut session = Session::new(&[("a", "1\n")]);
    let inner = Session::new(&[("b", "1\n")]);
    let add = ["-c", "protocol.file.allow=always", "submodule", "--quiet", "add"];
    session.git(&[&add[..], &[&inner.folder(), "sub"]].concat());
    session.git(&["commit", "--quiet", "-m", "Submodule"]);
    let sub = session.path("sub");
    let commit = ["-c", "user.name=T", "-c", "user.email=t@e", "commit", "-qm", "2"];
    run(&sub, &[&commit[..], &["--allow-empty"]].concat());
    let head = run(&sub, &["rev-parse", "HEAD"]);
    assert!(said(session.whole(Discard, Unstaged, "sub")).contains("submodule"));
    session.whole(Stage, Unstaged, "sub").unwrap();
    assert!(session.git(&["ls-files", "--stage", "sub"]).contains(head.trim()));
    assert_eq!(session.status(), "M  sub");
    session.whole(Unstage, Staged, "sub").unwrap();
    assert_eq!((session.status().as_str(), run(&sub, &["rev-parse", "HEAD"])), (" M sub", head));
}

#[test]
fn a_solved_conflict_is_staged_and_nothing_else_happens_to_it() {
    let mut session = Session::new(&[("a", "1\n"), ("b", "1\n")]);
    session.git(&["checkout", "--quiet", "-b", "other"]);
    session.commit(&[("a", "2\n")]);
    session.git(&["checkout", "--quiet", "main"]);
    session.commit(&[("a", "3\n")]);
    let folder = session.folder.path().to_owned();
    let merge =
        std::process::Command::new("git").arg("-C").arg(folder).args(["merge", "other"]).output();
    assert!(!merge.unwrap().status.success());
    assert!(said(session.whole(Discard, Unstaged, "a")).contains("conflict"));
    session.write("b", "2\n");
    session.part(Stage, Unstaged, "b", &["+2"]).unwrap();
    assert_eq!(session.staged("b"), "1\n2\n");
    session.write("a", "2 and 3\n");
    session.whole(Stage, Unstaged, "a").unwrap();
    assert_eq!(session.status(), "M  a\nMM b");
    session.whole(Unstage, Staged, "a").unwrap();
    assert_eq!(
        (session.status().as_str(), session.read("a").as_str()),
        (" M a\nMM b", "2 and 3\n")
    );
    assert_eq!(session.merges().as_deref(), Some("other"));
}

#[test]
fn an_older_view_changes_nothing() {
    let mut session = Session::new(&[("a", "1\n2\n3\n")]);
    session.write("a", "one\n2\n3\n");
    let shown = session.file(Unstaged, "a");
    let part = |lines| ChosenPart { area: Unstaged, path: "a".into(), id: shown.id, lines };
    let chosen = Some(indexes(&shown, &["-1", "+one"]));
    session.write("a", "one\n2\nthree\n");
    for act in [Stage, Discard] {
        for lines in [None, chosen.clone()] {
            assert_eq!(session.arrange(act, vec![part(lines)]), Err(Problem::Outdated));
        }
    }
    assert_eq!((session.staged("a").as_str(), session.discarded().len()), ("1\n2\n3\n", 0));
    // The index has changed instead of the file.
    session.write("a", "one\n2\n3\n");
    session.git(&["add", "a"]);
    assert_eq!(session.arrange(Stage, vec![part(chosen.clone())]), Err(Problem::Outdated));
    session.write("a", "one\ntwo\n3\n");
    assert_eq!(session.arrange(Stage, vec![part(chosen)]), Err(Problem::Outdated));
    // One outdated file stops the others.
    session.commit(&[("b", "1\n"), ("c", "1\n")]);
    session.write("b", "2\n");
    session.write("c", "2\n");
    let files = session.look(&[]).files;
    fs::remove_file(session.path("c")).unwrap();
    let part = |path: &str, id| ChosenPart { area: Unstaged, path: path.into(), id, lines: None };
    let parts = vec![part("b", files[0].id), part("c", files[1].id)];
    assert_eq!(session.arrange(Stage, parts), Err(Problem::Outdated));
    assert_eq!(session.status(), " M b\n D c");
}

#[test]
fn discarded_changes_can_come_back() {
    let mut session = Session::new(&[("a", "1\n2\n3\n"), ("gone", "1\n")]);
    session.write("a", "one\n2\nthree\n");
    session.write("new", "1\n2\n");
    session.write("folder/new", "1\n");
    fs::remove_file(session.path("gone")).unwrap();
    session.part(Discard, Unstaged, "a", &["-3", "+three"]).unwrap();
    assert_eq!(session.read("a"), "one\n2\n3\n");
    session.bring_back();
    assert_eq!(session.read("a"), "one\n2\nthree\n");
    session.whole(Discard, Unstaged, "a").unwrap();
    assert_eq!(session.read("a"), "1\n2\n3\n");
    session.bring_back();
    assert_eq!(session.read("a"), "one\n2\nthree\n");
    session.whole(Discard, Unstaged, "gone").unwrap();
    assert!(session.path("gone").exists());
    session.part(Discard, Untracked, "new", &["+2"]).unwrap();
    assert_eq!(session.read("new"), "1\n");
    session.whole(Discard, Untracked, "new").unwrap();
    session.whole(Discard, Untracked, "folder").unwrap();
    assert_eq!(session.status(), " M a");
    assert_eq!(session.bin(), ["folder", "new"]);
    let texts = session.discarded();
    assert_eq!(texts.len(), 6);
    let folder = dunce::canonicalize(session.folder.path()).unwrap();
    assert!(
        texts.iter().all(|text| text.starts_with(&format!("Discarded in {}", folder.display())))
    );
    assert!(texts.iter().any(|text| text.contains("\n+1\n")));
}

#[test]
fn a_staged_change_also_leaves_the_file() {
    let mut session = Session::new(&[("a", "1\n2\n3\n4\n5\n6\n7\n8\n9\n"), ("gone", "1\n")]);
    session.write("a", "one\n2\n3\n4\n5\n6\n7\n8\nnine\n");
    session.git(&["add", "a"]);
    session.git(&["rm", "--quiet", "gone"]);
    session.part(Discard, Staged, "a", &["-1", "+one"]).unwrap();
    let rest = "1\n2\n3\n4\n5\n6\n7\n8\nnine\n";
    assert_eq!((session.read("a").as_str(), session.staged("a").as_str()), (rest, rest));
    session.whole(Discard, Staged, "gone").unwrap();
    assert_eq!((session.status().as_str(), session.read("gone").as_str()), ("M  a", "1\n"));
    // An unstaged change in another place stays.
    session.write("a", "0\n1\n2\n3\n4\n5\n6\n7\n8\nnine\n");
    session.whole(Discard, Staged, "a").unwrap();
    assert_eq!(session.read("a"), "0\n1\n2\n3\n4\n5\n6\n7\n8\n9\n");
    assert_eq!(session.status(), " M a");
}

#[test]
fn a_discard_never_takes_an_unstaged_text_with_it() {
    let mut session = Session::new(&[("a", "1\n"), ("gone", "0\n"), ("old", "a\nb\nc\nd\n")]);
    session.write("a", "2\n");
    session.write("new", "1\n");
    session.git(&["add", "a", "new"]);
    session.write("a", "3\n");
    session.write("new", "2\n");
    session.git(&["rm", "--quiet", "gone"]);
    session.write("gone", "mine\n");
    session.git(&["mv", "old", "moved"]);
    session.write("old", "mine\n");
    let before = session.status();
    assert!(said(session.whole(Discard, Staged, "a")).contains("unstaged changes"));
    assert!(said(session.part(Discard, Staged, "a", &["-1", "+2"])).contains("unstaged changes"));
    assert!(said(session.whole(Discard, Staged, "new")).contains("unstaged changes"));
    assert!(said(session.whole(Discard, Staged, "gone")).contains("exists again"));
    assert!(said(session.whole(Discard, Staged, "moved")).contains("exists again"));
    assert_eq!((session.status(), session.bin().len()), (before, 0));
    let texts = ["a", "new", "gone", "old"].map(|name| session.read(name));
    assert_eq!(texts, ["3\n", "2\n", "mine\n", "mine\n"]);
}

/// Git would delete the new file to make place for the folder of the old one.
#[test]
fn a_new_file_with_the_name_of_an_old_folder_stays() {
    let mut session = Session::new(&[("d/deep/x", "1\n"), ("e/y", "a\nb\nc\nd\n")]);
    session.git(&["mv", "e/y", "moved"]);
    fs::remove_dir_all(session.path("d")).unwrap();
    session.write("d", "mine\n");
    fs::remove_dir(session.path("e")).unwrap();
    session.write("e", "mine too\n");
    let before = session.status();
    let text = said(session.whole(Discard, Unstaged, "d/deep/x"));
    assert_eq!(text, "d is no longer a folder. Rename or delete it first");
    assert!(said(session.whole(Discard, Staged, "moved")).starts_with("e is no longer a folder"));
    session.git(&["rm", "--quiet", "--cached", "d/deep/x"]);
    assert!(
        said(session.whole(Discard, Staged, "d/deep/x")).starts_with("d is no longer a folder")
    );
    session.git(&["reset", "--quiet", "--", "d/deep/x"]);
    // An ignored file is not in the view.
    session.write(".git/info/exclude", "/d\n");
    assert!(
        said(session.whole(Discard, Unstaged, "d/deep/x")).starts_with("d is no longer a folder")
    );
    session.write(".git/info/exclude", "");
    assert_eq!(session.status(), before);
    assert_eq!((session.read("d").as_str(), session.read("e").as_str()), ("mine\n", "mine too\n"));
    assert_eq!((session.discarded().len(), session.bin().len()), (0, 0));
}

/// Such as Git LFS without a network. Git deletes the file before the filter runs.
#[test]
fn a_discard_that_fails_changes_nothing() {
    let mut session = Session::empty();
    session.git(&["config", "filter.f.clean", "cat"]);
    session.git(&["config", "filter.f.smudge", "cat"]);
    session.git(&["config", "filter.f.required", "true"]);
    session.commit(&[
        (".gitattributes", "*.big filter=f\n"),
        ("d/a.big", "1\n"),
        ("old.big", "a\nb\nc\nd\n"),
        ("a", "1\n"),
    ]);
    session.git(&["config", "filter.f.smudge", "exit 1"]);
    session.write("d/a.big", "a day of work\n");
    let before = (session.status(), session.git(&["diff", "--cached"]));
    assert!(
        said(session.whole(Discard, Unstaged, "d/a.big")).starts_with("d/a.big is not discarded: ")
    );
    assert_eq!(session.read("d/a.big"), "a day of work\n");
    assert_eq!((session.status(), session.git(&["diff", "--cached"])), before);
    session.git(&["add", "d/a.big"]);
    session.git(&["mv", "old.big", "new.big"]);
    let before = (session.status(), session.git(&["diff", "--cached"]));
    for path in ["d/a.big", "new.big"] {
        said(session.whole(Discard, Staged, path));
        assert_eq!((session.status(), session.git(&["diff", "--cached"])), before, "{path}");
    }
    assert_eq!(session.read("d/a.big"), "a day of work\n");
    assert_eq!((session.discarded().len(), session.bin().len()), (0, 0));
    let copies = fs::read_dir(session.data.path().join("originals")).unwrap();
    assert_eq!(copies.count(), 0);

    // The files before the one that fails can come back.
    session.git(&["reset", "--quiet"]);
    session.write("a", "2\n");
    let files = session.look(&[]).files.into_iter().filter(|file| file.area == Unstaged);
    let part = |file: ChangedFile| {
        let ChangedFile { area, path, id, .. } = file;
        ChosenPart { area, path, id, lines: None }
    };
    let mut parts: Vec<_> = files.map(part).filter(|part| part.path != "old.big").collect();
    parts.sort_by_key(|part| part.path.len());
    assert!(said(session.arrange(Discard, parts)).starts_with("d/a.big is not discarded: "));
    assert_eq!(
        (session.read("a").as_str(), session.read("d/a.big").as_str()),
        ("1\n", "a day of work\n")
    );
    assert_eq!(session.undo(), Ok(vec!["a".into()]));
    assert_eq!(session.read("a"), "2\n");
}

/// The diff in the window has the text without the filter, so its lines are not those of the index.
#[test]
fn a_filter_of_the_repository_runs_for_the_whole_file() {
    let mut session = Session::empty();
    session.git(&["config", "filter.f.clean", "tr a b"]);
    session.git(&["config", "filter.f.smudge", "tr b a"]);
    session.commit(&[(".gitattributes", "a filter=f\n"), ("a", "a\n"), ("b", "1\n")]);
    session.write("a", "a\na\n");
    session.write("b", "2\n");
    let file = session.file(Unstaged, "a");
    assert_eq!(file.diff.as_ref().unwrap().notes.len(), 1);
    let part = ChosenPart { area: Unstaged, path: "a".into(), id: file.id, lines: Some(vec![0]) };
    assert_eq!(session.arrange(Stage, vec![part]), Err(Problem::BadChange));
    session.part(Stage, Unstaged, "b", &["-1", "+2"]).unwrap();
    session.whole(Stage, Unstaged, "a").unwrap();
    assert_eq!(session.staged("a"), "b\nb\n");
    session.whole(Unstage, Staged, "a").unwrap();
    session.whole(Discard, Unstaged, "a").unwrap();
    assert_eq!(session.read("a"), "a\n");
    session.bring_back();
    assert_eq!(session.read("a"), "a\na\n");
}

#[test]
fn an_act_needs_trust_and_a_look_does_not() {
    let mut session = Session::without_trust();
    session.commit(&[("a", "1\n")]);
    session.write("a", "2\n");
    let id = session.look(&[]).files[0].id;
    let part = ChosenPart { area: Unstaged, path: "a".into(), id, lines: None };
    for act in [Stage, Discard] {
        let answer = session.arrange(act, vec![part.clone()]);
        let Err(Problem::NotTrusted { project, program }) = answer else { panic!("{answer:?}") };
        assert_eq!(program, "Git");
        let folder = dunce::canonicalize(session.folder.path()).unwrap();
        assert_eq!((Path::new(&project.folder), project.has_subfolders), (folder.as_path(), true));
    }
    assert_eq!((session.status().as_str(), session.read("a").as_str()), (" M a", "2\n"));
    session.ask(shared::trust(session.folder.path())).unwrap();
    session.arrange(Stage, vec![part]).unwrap();
    assert_eq!(session.status(), "M  a");
}

#[cfg(unix)]
#[test]
fn names_with_special_characters_are_only_names() {
    let names = ["-a", "a\tb", "a\nb", "\"q\"", "b\\c", ":(top)d", "*", " e "];
    let files = names.map(|name| (name, "1\n2\n"));
    let mut session = Session::new(&files);
    for name in names {
        session.write(name, "1\ntwo\n3\n");
    }
    for name in names {
        session.part(Stage, Unstaged, name, &["+3"]).unwrap();
        assert_eq!(session.staged(name), "1\n2\n3\n", "{name:?}");
        session.part(Discard, Unstaged, name, &["-2", "+two"]).unwrap();
        assert_eq!(session.read(name), "1\n2\n3\n", "{name:?}");
        session.whole(Unstage, Staged, name).unwrap();
        session.whole(Discard, Unstaged, name).unwrap();
    }
    assert_eq!(session.status(), "");
}

#[cfg(unix)]
#[test]
fn a_name_that_is_not_utf_8_is_shown_and_refused() {
    use std::os::unix::ffi::OsStrExt;
    let mut session = Session::empty();
    let name = std::ffi::OsStr::from_bytes(b"a\xff");
    fs::write(session.folder.path().join(name), "1\n").unwrap();
    assert!(said(session.whole(Stage, Untracked, "a\u{fffd}")).contains("not UTF-8"));
}
