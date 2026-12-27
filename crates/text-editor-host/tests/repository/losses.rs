//! The changes that an abort or a skip of a stopped step discards, and their way back.

use std::collections::BTreeMap;
use std::fs;

use text_editor_protocol::{
    Answer, ChangeState, Discard, GitStep, Problem, Resumed, StepKind, StopAct,
};

use super::Session;
use super::stopped::{conflicts, divided, reason};

use StopAct::{Abort, Skip};

impl Session {
    /// Aborts the stopped step or skips its commit. Returns the names of the files in the copy.
    fn leave(&mut self, act: StopAct) -> Result<(Resumed, Vec<String>), Problem> {
        let stopped = self.stopped().unwrap();
        match self.step(GitStep::Resume { stopped, act })? {
            Answer::Resumed { done, kept } => {
                // The undo finds the same copy.
                let kept = kept.map(|own| Discard { age: 0, ..own });
                assert_eq!(self.last().map(|own| Discard { age: 0, ..own }), kept);
                let paths = kept.map(|own| own.paths);
                assert_ne!(paths.as_deref(), Some(&[][..]));
                Ok((done, paths.unwrap_or_default()))
            }
            other => panic!("{other:?}"),
        }
    }

    fn at_risk(&mut self) -> Vec<String> {
        self.look(&[]).at_risk
    }

    /// Whether Git has kept the files as it has left them. Older versions do not for each kind of step.
    fn knows_its_state(&self) -> bool {
        self.path(".git/AUTO_MERGE").exists()
    }

    /// The content of all files on the disk.
    fn texts(&self) -> BTreeMap<String, Vec<u8>> {
        let list = self.git(&["ls-files", "-z", "--cached", "--others", "--deduplicate"]);
        let names = list.split('\0').filter(|name| !name.is_empty());
        let texts = names.filter_map(|name| Some((name.into(), fs::read(self.path(name)).ok()?)));
        texts.collect()
    }
}

fn named(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| (*name).to_owned()).collect()
}

/// The branch `topic` has two commits. The first of them conflicts with the one of `main` in `a`, which is
/// in the current branch.
fn started() -> Session {
    let session =
        Session::new(&[("a", "1\n2\n3\n"), ("b", "1\n2\n3\n"), ("c", "1\n"), ("d", "1\n")]);
    session.git(&["switch", "--quiet", "--create", "topic"]);
    session.write("b", "one\n2\n3\n");
    session.write("new", "1\n");
    session.git(&["add", "b", "new"]);
    session.commit_file("a", "one\n2\n3\n");
    session.commit_file("d", "2\n");
    session.git(&["switch", "--quiet", "main"]);
    session.write("b", "uno\n2\n3\n");
    session.git(&["add", "b"]);
    session.commit_file("a", "uno\n2\n3\n");
    session
}

#[test]
fn a_skip_keeps_a_copy_of_the_changes_in_other_files() {
    for kind in ["--merge", "--apply"] {
        let mut session = started();
        session.git(&["switch", "--quiet", "topic"]);
        session.stop(&["rebase", kind, "main"]);
        let is_known = session.knows_its_state();
        assert!(is_known || kind == "--apply");
        let of_git = if is_known { named(&[]) } else { named(&["a", "b", "new"]) };
        assert_eq!(session.at_risk(), of_git);
        session.write("c", "2\n");
        session.write("untracked", "1\n");
        let expected = if is_known { named(&["c"]) } else { named(&["a", "b", "c", "new"]) };
        assert_eq!(session.at_risk(), expected);
        let done = session.leave(Skip).unwrap();
        assert_eq!(done, (Resumed::Finished, expected.clone()), "{kind}");
        assert_eq!(
            (session.read("c").as_str(), session.status().as_str()),
            ("1\n", "?? untracked")
        );
        assert_eq!(session.undo(), Ok(expected));
        let status = [" M c\n?? untracked", " M a\n M b\n M c\n?? new\n?? untracked"];
        assert_eq!(session.status(), status[usize::from(!is_known)]);
        // The next commit of the rebase has changed the other file.
        assert_eq!((session.read("c").as_str(), session.read("d").as_str()), ("2\n", "2\n"));
        assert_eq!(session.last(), None);
    }
}

#[test]
fn a_skip_can_stop_again_and_still_keeps_a_copy() {
    let mut session = divided();
    session.git(&["switch", "--quiet", "topic"]);
    session.stop(&["rebase", "main"]);
    session.write("c", "2\n");
    // This file is staged, and the commit does not change it.
    session.git(&["add", "c"]);
    assert_eq!(session.at_risk(), ["c"]);
    assert_eq!(session.leave(Skip), Ok((conflicts(&["a"]), named(&["c"]))));
    assert_eq!((session.read("c").as_str(), session.at_risk()), ("1\n", Vec::new()));
    let conflict = session.read("a");
    assert_eq!(session.undo(), Ok(named(&["c"])));
    assert_eq!((session.read("c"), session.read("a")), ("2\n".into(), conflict));
    session.git(&["rebase", "--abort"]);

    session.stop(&["rebase", "main"]);
    session.solve("a", "both\n");
    session.write("c", "2\n");
    assert_eq!(session.leave(Skip), Ok((conflicts(&["a"]), named(&["a", "c"]))));
    // The next commit has other conflicts in this file.
    assert_eq!(session.undo(), Err("a is different now, so the old text does not fit".into()));
    assert_eq!(session.read("c"), "1\n");
    assert!(session.discarded()[0].contains("\n-1\n+2\n"));
}

#[test]
fn an_abort_keeps_a_copy_of_the_solved_conflicts_and_leaves_the_others_to_git() {
    for command in [["merge", "topic~"], ["cherry-pick", "topic~"], ["am", ".git/mail"]] {
        let mut session = started();
        let mail = session.git(&["format-patch", "--stdout", "--full-index", "topic~2..topic~"]);
        session.write(".git/mail", mail);
        let head = session.id("HEAD");
        session.write("c", "2\n");
        let own = if command[0] == "am" { &["-c", "am.threeWay=true"][..] } else { &[] };
        session.stop(&[own, &command].concat());
        session.solve("a", "both\n2\n3\n");
        session.write("untracked", "1\n");
        let is_known = session.knows_its_state();
        assert!(is_known || command[0] == "am");
        // The merge has changed `b` and `new`, and the change in `c` stays.
        let expected = if is_known { named(&["a"]) } else { named(&["a", "b", "new"]) };
        assert_eq!(session.at_risk(), expected);
        let conflict = session.read("b");
        assert!(conflict.contains("<<<<<<<"));
        let done = session.leave(Abort).unwrap();
        assert_eq!(done, (Resumed::Finished, expected.clone()), "{command:?}");
        assert_eq!((session.id("HEAD"), session.stopped()), (head, None));
        assert_eq!(session.status(), " M c\n?? untracked");
        assert_eq!(session.undo(), Ok(expected));
        let (status, b) = if is_known {
            (" M a\n M c\n?? untracked", "uno\n2\n3\n")
        } else {
            (" M a\n M b\n M c\n?? new\n?? untracked", conflict.as_str())
        };
        assert_eq!((session.status().as_str(), session.read("b").as_str()), (status, b));
        assert_eq!((session.read("a"), session.read("c")), ("both\n2\n3\n".into(), "2\n".into()));
    }
}

#[test]
fn an_abort_of_a_rebase_keeps_a_copy_of_the_changes_of_the_user() {
    let mut session = started();
    session.git(&["switch", "--quiet", "topic"]);
    session.stop(&["rebase", "main"]);
    session.solve("a", "both\n2\n3\n");
    session.write("c", "2\n");
    assert_eq!(session.at_risk(), ["a", "c"]);
    let done = session.leave(Abort).unwrap();
    assert_eq!(done, (Resumed::Finished, named(&["a", "c"])));
    assert_eq!((session.read("c").as_str(), session.status().as_str()), ("1\n", ""));
    // The branch has its own commits again.
    assert_eq!(session.undo(), Err("a is different now, so the old text does not fit".into()));
    assert!(session.discarded()[0].contains("\n-uno\n+both\n"));

    // Without a change in the files of the commit, the text fits.
    session.stop(&["rebase", "main"]);
    session.write("c", "2\n");
    assert_eq!(session.leave(Abort), Ok((Resumed::Finished, named(&["c"]))));
    assert_eq!(session.undo(), Ok(named(&["c"])));
    assert_eq!((session.read("c").as_str(), session.status().as_str()), ("2\n", " M c"));
}

#[test]
fn renamed_and_deleted_files_come_back_as_the_user_has_left_them() {
    let mut session = started();
    session.stop(&["merge", "topic~"]);
    session.git(&["mv", "d", "moved"]);
    session.write("moved", "1\n2\n");
    session.git(&["add", "moved"]);
    session.git(&["rm", "--quiet", "c"]);
    // A conflict with the text of the last commit loses nothing, and neither does a new file of the
    // merge that the user has deleted.
    session.git(&["checkout", "HEAD", "--", "a"]);
    session.write("b", "uno\n2\n3\n");
    session.git(&["rm", "--quiet", "--force", "new"]);
    let expected = named(&["c", "d", "moved"]);
    assert_eq!(session.at_risk(), expected);
    assert_eq!(session.leave(Abort), Ok((Resumed::Finished, expected.clone())));
    assert_eq!(session.status(), "");
    assert_eq!(session.undo(), Ok(expected));
    assert_eq!(session.status(), " D c\n D d\n?? moved");
    assert_eq!(session.read("moved"), "1\n2\n");
}

#[test]
fn a_file_that_the_merge_has_renamed_comes_back_with_its_new_name() {
    let text = "1\n2\n3\n4\n5\n6\n";
    let mut session = Session::new(&[("a", "1\n"), ("old name", text)]);
    session.git(&["switch", "--quiet", "--create", "topic"]);
    session.git(&["mv", "old name", "new name"]);
    session.commit_file("a", "topic\n");
    session.git(&["switch", "--quiet", "main"]);
    session.commit_file("a", "main\n");
    session.stop(&["merge", "topic"]);
    let own = format!("{text}7\n");
    session.solve("new name", &own);
    assert_eq!(session.at_risk(), ["new name"]);
    assert_eq!(session.leave(Abort), Ok((Resumed::Finished, named(&["new name"]))));
    assert_eq!(session.undo(), Ok(named(&["new name"])));
    assert_eq!((session.read("new name"), session.read("old name")), (own, text.into()));
    assert_eq!(session.status(), "?? \"new name\"");
}

#[test]
fn an_unknown_state_of_git_leaves_nothing_out() {
    let mut session = started();
    session.stop(&["merge", "topic~"]);
    session.write("a", "both\n2\n3\n");
    assert_eq!(session.at_risk(), ["a"]);
    // Git does not find this object.
    session.write(".git/AUTO_MERGE", format!("{}\n", "1".repeat(40)));
    let expected = named(&["a", "b", "new"]);
    assert_eq!(session.at_risk(), expected);
    let before = session.texts();
    assert_eq!(session.leave(Abort), Ok((Resumed::Finished, expected.clone())));
    assert_eq!(session.undo(), Ok(expected));
    assert_eq!(session.texts(), before);
}

/// Only Linux has file names that are not UTF-8.
#[cfg(target_os = "linux")]
#[test]
fn a_name_that_is_not_utf_8_stays_with_git_or_stops_the_step() {
    use std::os::unix::ffi::OsStrExt;

    let session = started();
    let path = session.folder.path().join(std::ffi::OsStr::from_bytes(b"x\xff"));
    fs::write(&path, "1\n").unwrap();
    session.commit(&[]);
    let mut session = session;
    session.stop(&["merge", "topic~"]);
    session.solve("a", "both\n2\n3\n");
    fs::write(&path, "2\n").unwrap();
    session.git(&["add", "--update"]);
    assert_eq!(session.at_risk(), ["a", "x\u{fffd}"]);
    let said = reason(session.leave(Abort).map(|(done, _)| done));
    let expected = "Not aborted, because a copy of the changes is not possible: The name of x\u{fffd} is not UTF-8. Use Git in the terminal";
    assert_eq!(said, expected);
    assert_eq!((fs::read(&path).unwrap(), session.discarded()), (b"2\n".to_vec(), Vec::new()));
    // Without a change of the user, the name does not matter.
    session.git(&["checkout", "HEAD", "--", "x*"]);
    assert_eq!(session.leave(Abort), Ok((Resumed::Finished, named(&["a"]))));
}

#[test]
fn without_a_change_there_is_no_copy() {
    for act in [Skip, Abort] {
        for own in [None, Some("uno\n2\ntres\n")] {
            let mut session = divided();
            session.git(&["switch", "--quiet", "topic"]);
            session.stop(&["rebase", "main"]);
            if let Some(own) = own {
                // Git still lists the file, because the conflict is not staged as solved.
                session.write("a", own);
            }
            assert_eq!(session.at_risk(), Vec::<String>::new());
            assert_eq!(session.leave(act).unwrap().1, Vec::<String>::new());
            assert_eq!(session.discarded(), Vec::<String>::new(), "{act:?}");
        }
    }
    let mut session = divided();
    session.stop(&["cherry-pick", "topic~2"]);
    session.solve("a", "uno\n2\ntres\n");
    session.write("c", "2\n");
    assert_eq!(session.leave(Skip), Ok((Resumed::Finished, Vec::new())));
    assert_eq!((session.status().as_str(), session.discarded()), (" M c", Vec::new()));
}

#[test]
fn without_a_copy_the_step_does_not_run() {
    for (kind, act, what) in [("merge", Abort, "Not aborted"), ("cherry-pick", Skip, "Not skipped")]
    {
        let mut session = divided();
        session.stop(&[kind, "topic~2"]);
        session.solve("a", "both\n");
        let before = (session.status(), session.stopped());
        let store = session.data.path().join("discarded");
        fs::write(&store, "").unwrap();
        let said = reason(session.leave(act).map(|(done, _)| done));
        let expected = format!("{what}, because a copy of the changes is not possible: ");
        assert!(said.starts_with(&expected), "{said}");
        assert_eq!((session.status(), session.stopped()), before);
        assert_eq!(session.read("a"), "both\n");
        fs::remove_file(store).unwrap();
        assert_eq!(session.leave(act), Ok((Resumed::Finished, named(&["a"]))));
    }
}

#[test]
fn a_step_that_git_refuses_leaves_no_copy() {
    let mut session = divided();
    session.git(&["switch", "--quiet", "topic"]);
    session.stop(&["rebase", "main"]);
    let before = (session.status(), session.stopped());
    session.write(".git/index.lock", "");
    for act in [Skip, Abort] {
        let said = reason(session.leave(act).map(|(done, _)| done));
        assert!(said.starts_with("Not "), "{said}");
    }
    fs::remove_file(session.path(".git/index.lock")).unwrap();
    assert_eq!((session.status(), session.stopped()), before);
    assert_eq!(session.discarded(), Vec::<String>::new());
}

#[test]
fn git_gets_only_what_it_can_reset() {
    let mut session = divided();
    session.write(".git/info/exclude", "b\n");
    session.stop(&["cherry-pick", "topic~2"]);
    session.solve("a", "both\n");
    session.write("a", "later\n");
    session.write("added", "another text\n");
    session.git(&["add", "--intent-to-add", "added"]);
    for act in [Skip, Abort] {
        let expected = "Stage or discard the unstaged changes in a and added first";
        assert_eq!(reason(session.leave(act).map(|(done, _)| done)), expected);
    }
    session.git(&["add", "a", "added"]);
    // Git would replace this file, because it is on the list of the ignored ones.
    session.git(&["rm", "--quiet", "--cached", "b"]);
    session.write("b", "own\n");
    let expected = "b exists again as a new file. Rename or delete it first";
    assert_eq!(reason(session.leave(Abort).map(|(done, _)| done)), expected);
    assert_eq!((session.read("b").as_str(), session.discarded()), ("own\n", Vec::new()));
    fs::remove_file(session.path("b")).unwrap();
    let kept = named(&["a", "added", "b"]);
    assert_eq!(session.leave(Abort), Ok((Resumed::Finished, kept)));
    assert_eq!((session.read("b").as_str(), session.status().as_str()), ("1\n", ""));
}

#[test]
fn the_submodule_of_a_merge_does_not_stop_its_abort() {
    let library = Session::new(&[("a", "1\n")]);
    library.commit_file("a", "2\n");
    let mut session = divided();
    let add = ["-c", "protocol.file.allow=always", "submodule", "--quiet", "add"];
    session.git(&[&add[..], &[library.folder.path().to_str().unwrap(), "sub"]].concat());
    session.git(&["-C", "sub", "checkout", "--quiet", "HEAD~"]);
    session.git(&["commit", "--quiet", "--all", "-m", "Add sub"]);
    session.git(&["branch", "other"]);
    session.commit_file("a", "main\n");
    session.git(&["switch", "--quiet", "other"]);
    session.write("a", "other\n");
    session.git(&["-C", "sub", "checkout", "--quiet", "main"]);
    session.git(&["commit", "--quiet", "--all", "-m", "Move sub"]);
    session.git(&["switch", "--quiet", "main"]);
    session.git(&["-C", "sub", "checkout", "--quiet", "main~"]);
    session.stop(&["merge", "other"]);
    session.solve("a", "both\n");
    let files = session.look(&[]).files;
    assert_eq!(files.iter().filter(|file| file.state == ChangeState::Submodule).count(), 2);
    assert_eq!(session.leave(Abort), Ok((Resumed::Finished, named(&["a"]))));
    assert_eq!(session.status(), "");
    session.undo().unwrap();
    assert_eq!(session.status(), " M a");
}

#[test]
fn a_copy_has_all_kinds_of_conflicts() {
    let names = ["added", "binary", "gone here", "gone there", "no end", "windows", "é ü"];
    let text = "1\n2\n3\n4\n5\n6\n";
    let mut session = Session::new(&[
        ("gone here", "a\nb\nc\nd\n"),
        ("gone there", "e\nf\ng\nh\n"),
        ("old name", text),
        ("no end", "1\n2"),
        ("windows", "1\r\n2\r\n"),
        ("é ü", "1\n"),
        ("stays", "1\n"),
    ]);
    session.write("binary", b"\0\x01");
    session.commit(&[]);
    session.git(&["branch", "topic"]);
    for (branch, gone, own) in [("main", "gone here", "main"), ("topic", "gone there", "topic")] {
        session.git(&["switch", "--quiet", branch]);
        for name in names {
            session.write(name, format!("1\n{own}\n"));
        }
        session.write("binary", format!("\0{own}"));
        session.write("no end", format!("1\n{own}"));
        session.write("windows", format!("1\r\n{own}\r\n"));
        session.write(&format!("only {own}"), "1\n");
        fs::remove_file(session.path(gone)).unwrap();
        session.git(&["mv", "old name", &format!("name of {own}")]);
        session.commit(&[]);
    }
    session.git(&["switch", "--quiet", "main"]);
    // A merge keeps such a change in another file.
    for has_others in [false, true] {
        if has_others {
            session.write("stays", "2\n");
        }
        let start = (session.status(), session.texts());
        session.stop(&["merge", "topic"]);
        assert_eq!(session.stopped().unwrap().kind, StepKind::Merge);
        // The user changes all files with a conflict, and leaves the new file of the other branch.
        let own =
            ["added", "binary", "gone here", "gone there", "name of topic", "no end", "windows"];
        let mut expected = start.1.clone();
        for name in own {
            let text = [&fs::read(session.path(name)).unwrap()[..], b"own"].concat();
            session.write(name, &text);
            expected.insert(name.into(), text);
        }
        session.solve("é ü", "both\n");
        expected.insert("é ü".into(), b"both\n".to_vec());
        let all: Vec<_> = own.into_iter().chain(["é ü"]).map(str::to_owned).collect();
        assert_eq!(session.at_risk(), all);
        assert_eq!(session.leave(Abort), Ok((Resumed::Finished, all.clone())));
        assert_eq!((session.status(), session.texts()), start);
        assert_eq!(session.undo(), Ok(all));
        assert_eq!(session.texts(), expected);
        session.git(&["add", "--all"]);
        session.git(&["reset", "--quiet", "--hard"]);
    }
}

/// Returns a branch `topic` that is behind `main`. Its rebase stops with a conflict in `a`, and only `main`
/// has the first line of `changed.nb`.
fn with_filter() -> Session {
    let nb = "1\n2\n3\n4\n5\n";
    let session = Session::new(&[("a", "1\n"), ("changed.nb", nb), ("same.nb", nb)]);
    session.git(&["config", "filter.f.clean", "grep -v result || true"]);
    session.git(&["config", "filter.f.smudge", "cat"]);
    session.commit(&[(".gitattributes", "*.nb filter=f\n")]);
    session.git(&["switch", "--quiet", "--create", "topic"]);
    session.commit_file("a", "topic\n");
    session.git(&["switch", "--quiet", "main"]);
    session.write("changed.nb", format!("0\n{nb}"));
    session.git(&["add", "changed.nb"]);
    session.commit_file("a", "main\n");
    session.git(&["switch", "--quiet", "topic"]);
    session.stop(&["rebase", "main"]);
    session
}

/// Such as the results in a notebook.
#[test]
fn an_undo_of_an_abort_brings_the_text_back_that_a_filter_hides() {
    let mut session = with_filter();
    let old = "1\n2\n3\n4\nfive\nresult 7\n";
    session.write("same.nb", old);
    session.write("changed.nb", format!("0\n{old}"));
    let both = named(&["changed.nb", "same.nb"]);
    assert_eq!(session.leave(Abort), Ok((Resumed::Finished, both.clone())));
    assert_eq!(session.read("same.nb"), "1\n2\n3\n4\n5\n");
    assert_eq!(session.undo(), Ok(both));
    // The branch does not have the new line of `main`.
    assert_eq!((session.read("same.nb").as_str(), session.read("changed.nb").as_str()), (old, old));
}

#[test]
fn an_undo_of_an_abort_keeps_the_newer_text_that_a_filter_hides() {
    let mut session = with_filter();
    session.write("same.nb", "1\n2\n3\n4\nfive\nresult 7\n");
    session.leave(Abort).unwrap();
    session.write("same.nb", "result 8\n1\n2\n3\n4\n5\n");
    session.undo().unwrap();
    assert_eq!(session.read("same.nb"), "result 8\n1\n2\n3\n4\nfive\nresult 7\n");

    // Without a place for both texts, nothing changes, and the message has the path of the exact file.
    session.git(&["checkout", "--quiet", "--", "same.nb"]);
    session.stop(&["rebase", "main"]);
    let old = "1\n2\n3\n4\nfive\nresult 9\n";
    session.write("same.nb", old);
    session.leave(Abort).unwrap();
    let new = "1\n2\n3\n4\n5\nresult 10\n";
    session.write("same.nb", new);
    let id = session.last().unwrap().id;
    let step = GitStep::UndoDiscard { id };
    let Err(Problem::GitFailed { reason, output, .. }) = session.step(step) else { panic!() };
    assert_eq!(reason, "same.nb is different now, so the old text does not fit");
    assert_eq!(fs::read_to_string(output.lines().last().unwrap()).unwrap(), old);
    assert_eq!(session.read("same.nb"), new);
}

/// Git sees no change in such a file, but replaces it if the other commit has another version.
#[test]
fn an_abort_keeps_a_text_that_only_the_filter_hides() {
    let mut session = with_filter();
    let old = "1\n2\n3\n4\n5\nresult 7\n";
    session.write("changed.nb", format!("0\n{old}"));
    session.write("same.nb", old);
    let kept = session.leave(Abort).unwrap().1;
    assert_eq!(session.read("changed.nb"), "1\n2\n3\n4\n5\n");
    // Git can also replace a file with the same version, if its index does not have the new time yet.
    let is_same = session.read("same.nb") == old;
    let expected = if is_same { &["changed.nb"][..] } else { &["changed.nb", "same.nb"] };
    assert_eq!(kept, expected);
    assert_eq!(session.undo(), Ok(kept));
    assert_eq!((session.read("changed.nb").as_str(), session.read("same.nb").as_str()), (old, old));

    // Git does not start a rebase if the size of a file has changed since the index was written, also if the
    // filter hides the change.
    session.git(&["add", "changed.nb", "same.nb"]);
    // Without a loss, there is no copy.
    session.stop(&["rebase", "main"]);
    let old = "1\n2\n3\n4\n5\nresult 8\n";
    session.write("same.nb", old);
    session.write("changed.nb", "0\n1\n2\n3\n4\n5\n");
    let kept = session.leave(Abort).unwrap().1;
    assert_eq!(kept.is_empty(), session.read("same.nb") == old, "{kept:?}");
}

#[test]
fn new_and_deleted_files_with_a_filter_come_back_after_an_abort() {
    let mut session = with_filter();
    session.write("new.nb", "1\nresult 7\n");
    session.git(&["add", "new.nb"]);
    fs::remove_file(session.path("same.nb")).unwrap();
    let both = named(&["new.nb", "same.nb"]);
    assert_eq!(session.leave(Abort), Ok((Resumed::Finished, both.clone())));
    assert!(!session.path("new.nb").exists() && session.path("same.nb").exists());
    assert_eq!(session.undo(), Ok(both));
    assert_eq!(session.read("new.nb"), "1\nresult 7\n");
    assert!(!session.path("same.nb").exists());
}

/// Such as Git LFS without a network.
#[test]
fn the_exact_file_stays_if_the_filter_fails_for_the_old_commit() {
    let mut session = with_filter();
    session.git(&["config", "filter.f.required", "true"]);
    session.git(&["config", "filter.f.smudge", "exit 1"]);
    let old = "1\n2\n3\n4\nfive\nresult 7\n";
    session.write("same.nb", old);
    // Git cannot write the old version either, so the abort fails after it has started.
    let stopped = session.stopped().unwrap();
    let _ = session.step(GitStep::Resume { stopped, act: Abort });
    session.git(&["config", "filter.f.smudge", "cat"]);
    session.git(&["reset", "--quiet", "--hard"]);
    let id = session.last().unwrap().id;
    let undone = session.step(GitStep::UndoDiscard { id });
    let Err(Problem::GitFailed { output, .. }) = undone else { panic!("{undone:?}") };
    assert_eq!(fs::read_to_string(output.lines().last().unwrap()).unwrap(), old);
}

#[test]
fn an_undo_of_an_abort_keeps_the_line_ends() {
    for (setting, old) in
        [("true", "1\n2\nnew\n"), ("true", "1\r\n2\r\nnew\r\n"), ("input", "1\r\n2\r\nnew\r\n")]
    {
        let mut session = started();
        session.git(&["config", "core.autocrlf", setting]);
        session.write("c", "1\n2\n3\n");
        session.commit(&[]);
        session.stop(&["merge", "topic~"]);
        session.solve("a", "both\n2\n3\n");
        session.write("c", old);
        session.git(&["add", "c"]);
        let kept = session.leave(Abort).unwrap().1;
        assert!(kept.contains(&"c".to_owned()), "{kept:?}");
        assert_ne!(session.read("c"), old);
        session.undo().unwrap();
        assert_eq!(session.read("c"), old, "{setting}");
    }
}
