//! A look at a repository, which changes nothing and starts no program of it.

use std::fs;
use std::process::Command;

use text_editor_protocol::{Area, Call, ChangeState, GitStep, LastCommit, Problem, Upstream};

use super::{Session, lines, run, write_program};

/// The area, the path and the state of each file.
fn states(session: &mut Session) -> Vec<(Area, String, ChangeState)> {
    let files = session.look(&[]).files;
    assert!(files.iter().all(|file| file.diff.is_none()));
    files.into_iter().map(|file| (file.area, file.path, file.state)).collect()
}

#[test]
fn the_files_are_in_their_areas() {
    let mut session = Session::new(&[("both", "1\n"), ("gone", "1\n"), ("old name", "a\nb\nc\n")]);
    session.write("both", "2\n");
    session.write("new ü.txt", "1\n");
    session.git(&["add", "both", "new ü.txt"]);
    session.git(&["mv", "old name", "new name"]);
    session.write("both", "3\n");
    fs::remove_file(session.path("gone")).unwrap();
    session.write("notes/a.txt", "1\n");
    session.write("alone", "1\n");
    let from = "old name".to_owned();
    let expected = [
        (Area::Untracked, "alone", ChangeState::New),
        (Area::Untracked, "notes", ChangeState::NewFolder),
        (Area::Unstaged, "both", ChangeState::Modified),
        (Area::Unstaged, "gone", ChangeState::Deleted),
        (Area::Staged, "both", ChangeState::Modified),
        (Area::Staged, "new name", ChangeState::Renamed { from }),
        (Area::Staged, "new ü.txt", ChangeState::New),
    ];
    let expected = expected.map(|(area, path, state)| (area, path.to_owned(), state));
    assert_eq!(states(&mut session), expected);
    let renamed = session.file(Area::Staged, "new name").diff.unwrap();
    assert_eq!(renamed.notes, ["The content is the same"]);
}

#[test]
fn the_branch_comes_with_its_last_commit_and_its_upstream() {
    let mut session = Session::empty();
    let state = session.look(&[]);
    assert_eq!((state.branch.as_deref(), state.last, state.upstream), (Some("main"), None, None));
    session.commit(&[("a", "1\n")]);
    session.git(&["branch", "server"]);
    session.git(&["branch", "--quiet", "--set-upstream-to=server"]);
    session.git(&["commit", "--quiet", "--allow-empty", "-m", "Two words"]);
    let state = session.look(&[]);
    let id = session.git(&["rev-parse", "--short", "HEAD"]).trim().to_owned();
    assert_eq!(state.last, Some(LastCommit { id, title: "Two words".into() }));
    let upstream = |distance| Some(Upstream { name: "server".into(), distance });
    assert_eq!(state.upstream, upstream(Some((1, 0))));
    session.git(&["branch", "--quiet", "-D", "server"]);
    assert_eq!(session.look(&[]).upstream, upstream(None));
    session.git(&["checkout", "--quiet", "--detach"]);
    assert_eq!(session.look(&[]).branch, None);
}

#[test]
fn a_folder_without_a_repository_is_an_error() {
    let mut session = Session::empty();
    let elsewhere = tempfile::tempdir().unwrap();
    let folder = elsewhere.path().to_str().unwrap().to_owned();
    let answer = session.ask(Call::Repository { folder, open: Vec::new() });
    assert!(matches!(answer, Err(Problem::System(text)) if text.contains("not a git repository")));
}

#[test]
fn a_file_opens_to_its_diff() {
    let mut session = Session::new(&[("a", "1\n2\n3\n"), ("b", "1\r\n2\r\n"), ("c", "\0\n")]);
    session.write("a", "1\ntwo\n3");
    session.write("b", "1\r\n3\r\n");
    session.write("c", "\0\0\n");
    session.write("new", "1\n");
    session.write("empty", "");
    let file = session.file(Area::Unstaged, "a");
    let expected = [" 1", "-2", "-3", "+two", "+3", "\\ No newline at end of file"];
    assert_eq!(lines(&file), expected);
    assert!(file.diff.unwrap().is_divisible);
    assert_eq!(lines(&session.file(Area::Unstaged, "b")), [" 1", "-2", "+3"]);
    let binary = session.file(Area::Unstaged, "c").diff.unwrap();
    assert_eq!((binary.notes, binary.is_divisible), (vec!["A binary file".to_owned()], false));
    assert_eq!(lines(&session.file(Area::Untracked, "new")), ["+1"]);
    assert_eq!(session.file(Area::Untracked, "empty").diff.unwrap().notes, ["An empty file"]);
    session.git(&["add", "a", "new"]);
    assert_eq!(lines(&session.file(Area::Staged, "a")), expected);
    assert_eq!(lines(&session.file(Area::Staged, "new")), ["+1"]);
}

#[test]
fn another_text_has_another_number() {
    let mut session = Session::new(&[("a", "1\n2\n3\n")]);
    session.write("a", "1\n");
    let old = session.file(Area::Unstaged, "a").id;
    assert_eq!(session.file(Area::Unstaged, "a").id, old);
    session.write("a", "2\n");
    assert_ne!(session.file(Area::Unstaged, "a").id, old);
    // A closed file shows only its state, which is the same for each text.
    let closed = session.look(&[]).files[0].id;
    session.write("a", "3\n");
    assert_eq!(session.look(&[]).files[0].id, closed);
    fs::remove_file(session.path("a")).unwrap();
    assert_ne!(session.look(&[]).files[0].id, closed);
}

#[test]
fn a_long_diff_is_left_out_alone() {
    let long = "a long line of text\n".repeat(200_000);
    let mut session = Session::new(&[("a", ""), ("b", "1\n")]);
    session.write("a", long);
    session.write("b", "2\n");
    let files = session.look(&[(Area::Unstaged, "a"), (Area::Unstaged, "b")]).files;
    let diff = files[0].diff.as_ref().unwrap();
    assert_eq!(diff.notes, ["The diff is too large for this view"]);
    assert!(diff.hunks.is_empty() && !diff.is_divisible);
    assert_eq!(lines(&files[1]), ["-1", "+2"]);
}

#[test]
fn a_conflict_shows_both_sides() {
    let mut session = Session::new(&[("a", "1\n"), ("b", "1\n")]);
    session.git(&["checkout", "--quiet", "-b", "other"]);
    session.commit(&[("a", "2\n"), ("b", "2\n")]);
    session.git(&["checkout", "--quiet", "main"]);
    session.commit(&[("a", "3\n"), ("b", "3\n")]);
    let mut merge = Command::new("git");
    merge.arg("-C").arg(session.folder.path()).args(["merge", "--quiet", "other"]);
    assert!(!merge.output().unwrap().status.success());
    session.write("b", "2 and 3\n");
    let state = session.look(&[(Area::Unstaged, "a")]);
    assert_eq!(state.stopped.unwrap().other.as_deref(), Some("other"));
    let conflict = |has_marks| ChangeState::Conflict { has_marks };
    let found: Vec<_> = state.files.iter().map(|file| (file.area, file.state.clone())).collect();
    assert_eq!(found, [(Area::Unstaged, conflict(true)), (Area::Unstaged, conflict(false))]);
    assert!(lines(&state.files[0]).contains(&"++======="), "{:?}", lines(&state.files[0]));
    assert!(!state.files[0].diff.as_ref().unwrap().is_divisible);
}

#[test]
fn a_submodule_is_one_change() {
    let mut session = Session::new(&[("a", "1\n")]);
    let inner = Session::new(&[("b", "1\n")]);
    let allow = ["-c", "protocol.file.allow=always", "submodule", "--quiet", "add"];
    session.git(&[&allow[..], &[&inner.folder(), "sub dir"]].concat());
    session.git(&["commit", "--quiet", "-m", "Submodule"]);
    let sub = session.path("sub dir");
    run(
        &sub,
        &["-c", "user.name=T", "-c", "user.email=t@e", "commit", "-qm", "2", "--allow-empty"],
    );
    let file = session.file(Area::Unstaged, "sub dir");
    assert_eq!(file.state, ChangeState::Submodule);
    assert!(lines(&file)[0].starts_with("-Subproject commit "));
    assert!(!file.diff.unwrap().is_divisible);
}

/// Each program would write its name to the file `ran`.
#[test]
fn a_look_starts_no_program_of_the_repository() {
    let mut session = Session::without_trust();
    session.commit(&[("a", "1\n"), ("b", "1\n")]);
    let ran = session.path("ran");
    let program = |name: &str| format!("echo {name} >> '{}'; cat #", ran.display());
    for (name, value) in [
        ("filter.f.clean", program("clean")),
        ("filter.f.smudge", program("smudge")),
        ("diff.d.command", program("command")),
        ("diff.d.textconv", program("textconv")),
        ("diff.external", program("external")),
        ("core.fsmonitor", program("fsmonitor")),
        ("core.pager", program("pager")),
        ("pager.diff", program("pager")),
        ("log.showSignature", "true".into()),
        ("diff.submodule", "log".into()),
    ] {
        session.git(&["config", name, &value]);
    }
    session.write(".gitattributes", "* filter=f diff=d\n");
    for hook in ["post-index-change", "fsmonitor-watchman", "pre-commit", "post-checkout"] {
        write_program(&session.path(&format!(".git/hooks/{hook}")), &program(hook));
    }
    let index = fs::read(session.path(".git/index")).unwrap();
    session.write("a", "2\n");
    session.write("b", "2\n");
    session.write("new", "2\n");
    let open = [(Area::Unstaged, "a"), (Area::Untracked, "new"), (Area::Unstaged, "b")];
    let state = session.look(&open);
    assert_eq!(state.last.unwrap().title, "Start");
    let changed = state.files.iter().find(|file| file.path == "a").unwrap();
    assert_eq!(lines(changed), ["-1", "+2"]);
    let diff = changed.diff.as_ref().unwrap();
    assert_eq!(diff.notes, ["The filter of the repository did not run for this diff"]);
    assert!(!diff.is_divisible);
    assert!(!ran.exists(), "{}", session.read("ran"));
    assert_eq!(fs::read(session.path(".git/index")).unwrap(), index);
    // The same question in a terminal starts them.
    session.git(&["diff"]);
    assert!(ran.exists());

    // A signed commit starts the program for its signature.
    fs::remove_file(&ran).unwrap();
    let gpg = session.path(".git/gpg");
    write_program(&gpg, &format!("#!/bin/sh\necho gpg >> '{}'\n", ran.display()));
    session.git(&["config", "gpg.program", gpg.to_str().unwrap()]);
    let signature = "gpgsig -----BEGIN PGP SIGNATURE-----\n \n a\n -----END PGP SIGNATURE-----\n\n";
    let signed =
        session.git(&["cat-file", "commit", "HEAD"]).replacen("\n\n", &format!("\n{signature}"), 1);
    session.write(".git/signed", signed);
    let id = session.git(&["hash-object", "-t", "commit", "-w", ".git/signed"]).trim().to_owned();
    session.git(&["update-ref", "HEAD", &id]);
    assert_eq!(session.look(&[]).last.unwrap().title, "Start");
    session.step(GitStep::Log { count: 9 }).unwrap();
    session.step(GitStep::Show { id }).unwrap();
    assert!(!ran.exists(), "{}", session.read("ran"));
    session.git(&["log"]);
    assert_eq!(session.read("ran"), "gpg\n");
}
