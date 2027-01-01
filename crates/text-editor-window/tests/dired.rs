//! The listing of a folder, against a list of calls in place of a host.
#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod session;

use session::Session;
use session::listing::{
    file, folder, here, item, items, line, lines, listed, listing, names, show,
};
use text_editor_protocol::{Answer, Call, FileId, ItemKind, Kind, Problem, Span, Standing};
use text_editor_window::{Effect, Tone};

fn standing(path: &str, signs: &str) -> Standing {
    let signs: Vec<_> = signs.chars().collect();
    Standing { path: path.into(), signs: [signs[0], signs[1]] }
}

/// Gives the last call for the standings of a folder its answer.
fn tell_git(session: &mut Session, standings: Vec<Standing>) {
    let call = session.last(|call| matches!(call, Call::Standings { .. }));
    session.reply(call, Ok(Answer::Standings { branch: Some("main".into()), standings }));
}

#[test]
fn a_folder_shows_its_folders_first_and_numbers_in_order() {
    let mut session = listing();
    assert_eq!(
        lines(&mut session),
        [
            "  /home/work:",
            "  src/           Sep  9  2001",
            "  a.rs      700  Sep 12  2001",
            "  b9.rs       5  Sep 10  2001",
            "  b10.rs   2.0k  Sep 11  2001",
        ]
    );
    let mode = session.editor.screen(20, 60).mode.to_string();
    assert_eq!(mode, "U:%%-  work  All  (Dired by name)");
}

#[test]
fn the_cursor_starts_on_the_first_file_and_moves_by_line() {
    let mut session = listing();
    assert_eq!(here(&session), "src");
    session.press("n SPC");
    assert_eq!(here(&session), "b9.rs");
    session.press("p");
    assert_eq!(here(&session), "a.rs");
    let rows = session.editor.screen(20, 60).rows;
    assert_eq!(rows[2].cursors, [2]);
    assert!(rows[2].is_current);
}

#[test]
fn a_name_in_the_form_of_a_color_is_no_swatch() {
    let mut session = Session::new();
    show(&mut session, "/home/work", vec![file("#101820.txt", 1, 1)]);
    let rows = session.editor.screen(20, 60).rows;
    assert!(rows.iter().all(|row| row.swatches.is_empty()));
}

#[test]
fn a_letter_changes_no_name() {
    let mut session = listing();
    let before = session.text();
    session.press("z DEL C-k RET");
    assert_eq!(session.text(), before);
    session.press("z");
    assert_eq!(session.editor.message(), "z is undefined here");
    assert!(!session.editor.is_modified());
}

#[test]
fn enter_opens_a_file_or_a_folder() {
    let mut session = listing();
    session.press("n RET");
    assert_eq!(session.calls.last().unwrap().call, Call::Open { path: "/home/work/a.rs".into() });
    let opened =
        Answer::Opened { file: FileId(0), path: "/home/work/a.rs".into(), text: "x".into() };
    session.answer(Ok(opened));
    assert_eq!(session.text(), "x");
    session.press("C-x b RET M-< n f");
    assert_eq!(session.calls.last().unwrap().call, Call::List { path: "/home/work/src".into() });
    session.answer(Ok(listed("/home/work/src", vec![file("lib.rs", 1, 0)])));
    assert_eq!(session.text(), "/home/work/src:\nlib.rs");
    assert_eq!(session.editor.name(), "src");
    session.press("M-< RET");
    assert_eq!(session.editor.message(), "No file on this line");
}

#[test]
fn the_folder_above_opens_with_the_cursor_on_the_old_one() {
    let mut session = listing();
    session.press("^");
    assert_eq!(session.calls.last().unwrap().call, Call::List { path: "/home".into() });
    session.answer(Ok(listed("/home", vec![folder("play"), folder("work")])));
    assert_eq!(here(&session), "work");
    show(&mut session, "/", vec![folder("home")]);
    session.press("^");
    assert_eq!(session.editor.message(), "No parent folder");
}

#[test]
fn each_folder_has_one_listing_that_keeps_its_cursor() {
    let mut session = listing();
    session.press("n n");
    show(&mut session, "/home", vec![folder("work")]);
    session.press("RET");
    session.answer(Ok(listed("/home/work", items())));
    assert_eq!(here(&session), "b9.rs");
    session.press("C-x b");
    assert_eq!(session.editor.offers().len(), 1);
}

#[test]
fn a_folder_opens_in_place() {
    let mut session = listing();
    session.press("TAB");
    assert_eq!(session.calls.last().unwrap().call, Call::List { path: "/home/work/src".into() });
    session.answer(Ok(listed("/home/work/src", vec![file("lib.rs", 1, 0), folder("deep")])));
    assert_eq!(names(&mut session)[..4], ["src", "deep", "lib.rs", "a.rs"]);
    let shown = lines(&mut session);
    assert!(shown[2].starts_with("    deep/"), "{}", shown[2]);
    session.press("n n RET");
    let path = "/home/work/src/lib.rs".into();
    assert_eq!(session.calls.last().unwrap().call, Call::Open { path });
    session.press("C-g p p i");
    assert_eq!(names(&mut session), ["src", "a.rs", "b9.rs", "b10.rs"]);
    session.press("n i");
    assert_eq!(session.editor.message(), "a.rs is not a folder");
}

#[test]
fn a_refresh_keeps_the_cursor_on_its_file() {
    let mut session = listing();
    session.press("n n g");
    let new = vec![file("0", 1, 0), file("a.rs", 1, 0), file("b9.rs", 1, 0)];
    let call = session.last(|call| matches!(call, Call::List { .. }));
    session.reply(call, Ok(listed("/home/work", new)));
    assert_eq!(names(&mut session), ["0", "a.rs", "b9.rs"]);
    assert_eq!(here(&session), "b9.rs");
    session.press("g");
    let call = session.last(|call| matches!(call, Call::List { .. }));
    session.reply(call, Ok(listed("/home/work", vec![file("a.rs", 1, 0)])));
    assert_eq!(here(&session), "a.rs");
}

#[test]
fn a_refresh_reads_the_folders_in_place_too() {
    let mut session = listing();
    session.press("i");
    session.answer(Ok(listed("/home/work/src", vec![file("lib.rs", 1, 0)])));
    session.calls.clear();
    session.press("g");
    let calls: Vec<_> = session.calls.iter().map(|request| request.call.clone()).collect();
    let list = |path: &str| Call::List { path: path.into() };
    let git = Call::Standings { folder: "/home/work".into() };
    assert_eq!(calls, [list("/home/work"), list("/home/work/src"), git]);
    let gone = session.calls[1].id;
    session.reply(gone, Err(Problem::System("it is gone".into())));
    assert_eq!(names(&mut session), ["src", "a.rs", "b9.rs", "b10.rs"]);
}

#[test]
fn the_order_goes_from_names_to_dates_to_sizes() {
    let mut session = listing();
    session.press("s");
    assert_eq!(names(&mut session), ["src", "a.rs", "b10.rs", "b9.rs"]);
    assert!(session.editor.screen(20, 60).mode.to_string().ends_with("(Dired by date)"));
    session.press("s");
    assert_eq!(names(&mut session), ["src", "b10.rs", "a.rs", "b9.rs"]);
    session.press("s");
    assert_eq!(names(&mut session), ["src", "a.rs", "b9.rs", "b10.rs"]);
}

#[test]
fn git_is_told_beside_each_name() {
    let mut session = listing();
    let standings = vec![
        standing("b9.rs", "??"),
        standing("a.rs", "M "),
        standing("src/deep/x.rs", " M"),
        standing("b10.rs", "!!"),
    ];
    tell_git(&mut session, standings);
    let screen = session.editor.screen(20, 60);
    assert_eq!(screen.mode.branch.as_deref(), Some("main"));
    let shown: Vec<_> = screen.rows.iter().map(line).collect();
    assert_eq!(
        shown[1..],
        [
            "  src/     M        Sep  9  2001",
            "  a.rs    M    700  Sep 12  2001",
            "  b9.rs   ??     5  Sep 10  2001",
            "  b10.rs      2.0k  Sep 11  2001",
        ]
    );
    let tone = |row: usize, text: &str| {
        screen.rows[row].pieces.iter().find(|piece| piece.text == text).unwrap().tone
    };
    assert_eq!([tone(1, "src"), tone(1, "M")], [Tone::Folder, Tone::Changed]);
    assert_eq!([tone(3, "b9.rs"), tone(3, "?")], [Tone::Plain, Tone::New]);
    assert_eq!(tone(4, "b10.rs"), Tone::Quiet);
}

#[test]
fn what_git_ignores_can_hide() {
    let mut session = listing();
    tell_git(&mut session, vec![standing("src", "!!"), standing("a.rs", "??")]);
    session.press("C-x M-o");
    assert_eq!(names(&mut session), ["a.rs", "b9.rs", "b10.rs"]);
    session.press("C-x M-o");
    assert_eq!(names(&mut session).len(), 4);
}

#[test]
fn all_in_a_new_or_ignored_folder_is_new_or_ignored() {
    let mut session = listing();
    session.press("i");
    session.answer(Ok(listed("/home/work/src", vec![file("lib.rs", 1, 0)])));
    tell_git(&mut session, vec![standing("src", "??")]);
    assert!(lines(&mut session)[2].contains("??"));
    session.press("g");
    tell_git(&mut session, vec![standing("", "!!")]);
    session.press("C-x M-o");
    assert_eq!(names(&mut session), Vec::<String>::new());
}

#[test]
fn a_key_shows_the_line_of_ls() {
    let mut session = listing();
    session.press("(");
    let shown = lines(&mut session);
    assert_eq!(shown[1], "  drwxr-xr-x 1 me us    0 Sep  9  2001 src/");
    assert_eq!(shown[4], "  -rw-r--r-- 1 me us 2048 Sep 11  2001 b10.rs");
    assert_eq!(session.editor.screen(20, 60).rows[1].cursors, [39]);
    session.press("(");
    assert!(lines(&mut session)[4].starts_with("  b10.rs"));
}

#[test]
fn a_link_shows_its_target() {
    let link = |is_folder| ItemKind::Link { target: "far/away".into(), is_folder };
    let mut session = Session::new();
    show(
        &mut session,
        "/a",
        vec![item("to-file", link(false), 8, 0), item("to", link(true), 8, 0)],
    );
    let shown = lines(&mut session);
    assert!(
        shown[1].starts_with("  to/") && shown[1].ends_with("2001  -> far/away"),
        "{}",
        shown[1]
    );
    session.press("(");
    assert!(lines(&mut session)[2].ends_with("to-file -> far/away"));
    session.press("RET");
    assert_eq!(session.calls.last().unwrap().call, Call::List { path: "/a/to".into() });
}

#[test]
fn a_narrow_window_has_the_names_first() {
    let name = "a-long-name-for-a-file-in-a-folder.txt";
    let mut session = Session::new();
    show(&mut session, "/a", vec![file(name, 5, 0)]);
    let mut row = |width| {
        session.editor.set_size(20, width);
        line(&session.editor.screen(20, width).rows[1])
    };
    assert_eq!(row(80), format!("  {name}      5  Sep  9  2001"));
    assert_eq!(row(50), "  a-long-name-for-a-file-in-\u{2026}      5  Sep  9  2001");
    assert_eq!(row(30), "  a-long-name-for-a-fi\u{2026}      5");
    assert_eq!(row(20), "  a-long-name-for-a\u{2026}");
}

#[test]
fn a_folder_is_asked_for() {
    let mut session = Session::with("");
    session.press("C-x d");
    assert_eq!(session.editor.screen(20, 60).bottom, "Dired: /");
    session.press("RET");
    assert_eq!(session.calls.last().unwrap().call, Call::List { path: "/".into() });
    session.answer(Ok(listed("/", vec![folder("src")])));
    session.press("C-x d s r c RET");
    assert_eq!(session.calls.last().unwrap().call, Call::List { path: "/src".into() });
    session.answer(Err(Problem::System("No such folder".into())));
    assert_eq!(session.editor.message(), "No such folder");
    session.press("C-x d / x RET");
    assert_eq!(session.calls.last().unwrap().call, Call::List { path: "/x".into() });
}

#[test]
fn a_prompt_for_a_folder_starts_with_the_current_one_in_scratch() {
    let mut session = Session::new();
    session.press("C-x d");
    session.answer(Ok(listed("/home/work", items())));
    assert_eq!(session.editor.screen(20, 60).bottom, "Dired: /home/work/");
    session.press("RET");
    assert_eq!(session.calls.last().unwrap().call, Call::List { path: "/home/work/".into() });

    // Before the response, an empty input is the current folder.
    let mut session = Session::new();
    session.press("C-x d RET");
    assert_eq!(session.calls.last().unwrap().call, Call::List { path: ".".into() });
    assert_eq!(session.calls.len(), 2);
}

#[test]
fn the_folder_of_a_file_opens_with_the_cursor_on_it() {
    let mut session = Session::new();
    session.open(FileId(0), "/home/work/b9.rs", "text");
    session.press("C-x C-j");
    assert_eq!(session.calls.last().unwrap().call, Call::List { path: "/home/work".into() });
    session.answer(Ok(listed("/home/work", items())));
    assert_eq!(here(&session), "b9.rs");
    session.press("C-x C-j");
    assert_eq!(session.calls.last().unwrap().call, Call::List { path: "/home".into() });
}

#[test]
fn a_listing_is_a_buffer() {
    let mut session = Session::with("text");
    show(&mut session, "/home/work", items());
    session.press("C-x b");
    assert_eq!(session.editor.offers(), [("a.rs".into(), String::new())]);
    session.press("RET C-x b");
    assert_eq!(session.editor.offers(), [("work".into(), String::new())]);
    session.press("RET q");
    assert_eq!(session.text(), "text");
    session.press("C-x b RET C-x k");
    assert_eq!(session.text(), "text");
    session.press("C-x b");
    assert_eq!(session.editor.message(), "No other file is open");
}

#[test]
fn a_listing_that_comes_during_a_prompt_waits() {
    let mut session = Session::with("text");
    session.press("M-x");
    let open = session.request("/home/work");
    session.reply(open, Ok(listed("/home/work", items())));
    assert_eq!(session.text(), "text");
    session.press("C-g");
    assert_eq!(session.editor.name(), "work");
}

#[test]
fn a_click_puts_the_cursor_into_a_name() {
    let mut session = listing();
    session.editor.screen(20, 60);
    session.editor.click(3, 4, false);
    assert_eq!(session.editor.screen(20, 60).rows[3].cursors, [4]);
    session.editor.click(2, 0, false);
    assert_eq!(session.editor.screen(20, 60).rows[2].cursors, [2]);
}

#[test]
fn a_command_of_a_listing_needs_one() {
    let mut session = Session::with("text");
    session.press("M-x");
    session.write("dired-sort");
    session.press("RET");
    assert_eq!(session.editor.message(), "This command works only in a dired listing");
}

#[test]
fn the_window_looks_at_the_folder_again_when_it_gets_the_focus() {
    let mut session = listing();
    session.calls.clear();
    let effects = session.editor.look();
    session.take(effects);
    let calls: Vec<_> = session.calls.iter().map(|request| request.call.clone()).collect();
    let path = "/home/work".to_owned();
    assert_eq!(calls, [Call::List { path: path.clone() }, Call::Standings { folder: path }]);
}

/// The last call for the text of a preview.
fn read(session: &Session) -> (u64, String) {
    let id = session.last(|call| matches!(call, Call::Read { .. }));
    let request = session.calls.iter().find(|request| request.id == id).unwrap();
    let Call::Read { path } = &request.call else { panic!("{request:?}") };
    (id, path.clone())
}

fn preview(session: &mut Session) -> Option<(String, String)> {
    let pane = session.editor.screen(20, 60).documentation?;
    Some((pane.mode.to_string(), pane.lines().join("\n")))
}

#[test]
fn a_preview_follows_the_cursor() {
    let mut session = listing();
    session.press("n C-o");
    let (id, path) = read(&session);
    assert_eq!(path, "/home/work/a.rs");
    session.reply(id, Ok(Answer::Text("fn a() {\n\tb();\n}\n".into())));
    let (mode, text) = preview(&mut session).unwrap();
    assert_eq!(mode, "U:%%-  a.rs  All  (1,1)  (Preview)");
    assert_eq!(text, "fn a() {\n    b();\n}\n");
    assert!(session.editor.screen(20, 60).mode.is_active, "the keys stay in the listing");

    session.press("n");
    let (late, path) = read(&session);
    assert_eq!(path, "/home/work/b9.rs");
    session.press("n");
    let (id, path) = read(&session);
    assert_eq!(path, "/home/work/b10.rs");
    session.reply(late, Ok(Answer::Text("late".into())));
    session.reply(id, Err(Problem::NotText));
    let (mode, text) = preview(&mut session).unwrap();
    assert_eq!(mode, "U:%%-  b10.rs  All  (1,1)  (Preview)");
    assert_eq!(text, "The file is not UTF-8 text");

    session.press("M-< n");
    let (id, path) = read(&session);
    assert_eq!(path, "/home/work/src");
    session.reply(id, Ok(listed("/home/work/src", vec![file("lib.rs", 1, 0), folder("deep")])));
    assert_eq!(preview(&mut session).unwrap().1, "deep/\nlib.rs");
    let is_open = |call: &Call| matches!(call, Call::Open { path } if path != "/home/work");
    assert!(!session.calls.iter().any(|request| is_open(&request.call)), "no server starts");
    session.press("C-o");
    assert_eq!(preview(&mut session), None);
}

#[test]
fn a_preview_has_the_colors_of_its_own_code() {
    let mut session = listing();
    session.press("n C-o");
    let kinds = |session: &mut Session| {
        let pane = session.editor.screen(20, 60).documentation.unwrap();
        pane.rows.iter().flat_map(|row| &row.parts).filter_map(|part| part.kind).collect::<Vec<_>>()
    };
    let colors = |kind| Answer::Colors(vec![vec![vec![Span { start: 0, end: 2, kind }]; 2]]);
    session.answer(Ok(Answer::Text("fn a() {}\n".into())));
    let code = vec!["fn a() {}\n".to_owned()];
    let asked = |session: &Session| session.last(|call| matches!(call, Call::Color { .. }));
    let first = asked(&session);
    let call = session.calls.last().unwrap().call.clone();
    assert_eq!(call, Call::Color { path: "/home/work/a.rs".into(), code });
    assert_eq!(kinds(&mut session), []);
    session.reply(first, Ok(colors(Kind::Keyword)));
    assert_eq!(kinds(&mut session), [Kind::Keyword]);

    session.press("n");
    let (id, _) = read(&session);
    session.reply(id, Ok(Answer::Text("use b;\n".into())));
    let old = asked(&session);
    session.press("n");
    let (id, _) = read(&session);
    session.reply(id, Ok(Answer::Text("mod c;\n".into())));
    session.reply(old, Ok(colors(Kind::Comment)));
    assert_eq!(kinds(&mut session), [], "the colors are for another file");
    // A folder has no code.
    session.press("M-< n");
    let (id, _) = read(&session);
    session.reply(id, Ok(listed("/home/work/src", vec![file("lib.rs", 1, 0)])));
    assert!(matches!(session.calls.last().unwrap().call, Call::Read { .. }));
}

#[test]
fn a_preview_can_be_read_and_not_changed() {
    let mut session = listing();
    session.press("n C-o");
    let text = (0..40).map(|line| line.to_string()).collect::<Vec<_>>().join("\n");
    session.answer(Ok(Answer::Text(text.clone())));
    assert!(preview(&mut session).unwrap().1.starts_with("0\n"));
    session.press("C-x o next");
    assert!(preview(&mut session).unwrap().1.starts_with("6\n"));
    // The same text does not go back to its start.
    let effects = session.editor.look();
    session.take(effects);
    session.press("C-n");
    let (id, _) = read(&session);
    session.reply(id, Ok(Answer::Text(text)));
    assert!(preview(&mut session).unwrap().1.starts_with("6\n"));
    session.press("x");
    assert!(session.editor.message().starts_with("Press q"));
    assert!(preview(&mut session).unwrap().1.starts_with("6\n"));
    session.press("q");
    assert_eq!(preview(&mut session), None);
    session.press("n");
    assert_eq!(here(&session), "b9.rs");
}

#[test]
fn a_long_line_of_a_preview_is_not_broken() {
    let mut session = listing();
    session.editor.set_size(20, 60);
    session.press("n C-o");
    let line = "0123456789".repeat(10);
    session.answer(Ok(Answer::Text(format!("{line}\n\ta\n"))));
    assert_eq!(preview(&mut session).unwrap().1, format!("{}\n    a\n", &line[..60]));
    session.press("C-x o C-e");
    assert_eq!(preview(&mut session).unwrap().1.lines().next(), Some(&line[41..]));
    session.press("C-x h M-w");
    assert_eq!(session.effects, [Effect::Copy(format!("{line}\n\ta\n"))]);
}

#[test]
fn a_preview_ends_with_its_listing() {
    let mut session = listing();
    session.press("n C-o RET");
    let path = "/home/work/a.rs".to_owned();
    session.answer(Ok(Answer::Opened { file: FileId(0), path, text: "x".into() }));
    assert_eq!(session.text(), "x");
    assert_eq!(preview(&mut session), None);
}

#[test]
fn a_preview_reads_the_file_again_with_the_folder() {
    let mut session = listing();
    session.press("n C-o");
    session.answer(Ok(Answer::Text("old".into())));
    session.calls.clear();
    session.press("p n");
    assert_eq!(read(&session).1, "/home/work/a.rs");
    session.answer(Ok(Answer::Text("old".into())));
    session.calls.clear();
    session.press("g");
    let (id, _) = read(&session);
    session.reply(id, Ok(Answer::Text("new".into())));
    assert_eq!(preview(&mut session).unwrap().1, "new");
}

#[test]
fn a_folder_that_is_gone_is_named_and_a_terminal_starts_in_the_shown_one() {
    let mut session = listing();
    session.press("g");
    let read = session.last(|call| matches!(call, Call::List { .. }));
    session.reply(read, Err(Problem::System("No such file or directory".into())));
    let message = "Could not read /home/work again: No such file or directory";
    assert_eq!(session.editor.message(), message);

    session.press("C-x t");
    let folder = Some("/home/work".into());
    let is_start = |call: &Call| matches!(call, Call::StartTerminal { file: None, folder: own, .. } if *own == folder);
    assert!(session.calls.iter().any(|request| is_start(&request.call)), "{:?}", session.calls);
}
