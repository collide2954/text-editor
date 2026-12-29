#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod session;

use session::Session;
use text_editor_protocol::{Answer, Call, Event, FileId, Grid, Problem, TerminalId};
use text_editor_window::{DocumentationPane, Effect, Hint, Pane, Screen};

const TERMINAL: TerminalId = TerminalId(0);

/// A file in a window with 20 rows.
fn session() -> Session {
    let mut session = Session::with("one();");
    session.editor.set_size(20, 80);
    session
}

fn screen(session: &mut Session) -> Screen {
    session.editor.screen(20, 70)
}

fn names(session: &mut Session) -> Vec<String> {
    session.editor.offers().into_iter().map(|(name, _)| name).collect()
}

fn completions(session: &mut Session) -> DocumentationPane {
    let pane = screen(session).documentation.unwrap();
    assert_eq!(pane.mode.name, "*Completions*");
    pane
}

fn with_terminal() -> Session {
    let mut session = session();
    session.press("C-x t");
    session.answer(Ok(Answer::Terminal { terminal: TERMINAL }));
    session
}

fn with_help() -> Session {
    let mut session = session();
    session.press("C-h .");
    session.answer(Ok(Answer::Description { title: "fn one()".into(), text: Vec::new() }));
    session
}

#[test]
fn an_input_method_does_not_take_the_letter_of_a_command_or_an_answer() {
    let wants_key = |keys: &str| {
        let mut session = with_help();
        session.press(keys);
        screen(&mut session).wants_key
    };
    // The keys go to the documentation first, where q closes it.
    for keys in ["C-g", "C-x", "C-x o C-x", "C-x o a C-x C-c"] {
        assert!(wants_key(keys), "{keys}");
    }
    for keys in ["C-x o", "C-x C-f", "C-x o C-x C-f", "C-x o M-x"] {
        assert!(!wants_key(keys), "{keys}");
    }
}

#[test]
fn the_choices_stand_behind_the_text_with_their_keys() {
    let mut session = session();
    session.press("M-x g i t");
    let screen = screen(&mut session);
    assert_eq!(screen.bottom, "M-x git");
    let expected = [("git-commit", "C-x v c"), ("git-stage", "C-x v a"), ("git-status", "C-x g")];
    assert_eq!(session.editor.offers(), expected.map(|(name, keys)| (name.into(), keys.into())));
    assert_eq!(screen.documentation, None);
}

/// A second prompt never covers the first one. A key sequence closes the first one before its command
/// opens another, and a single key such as `M-x` does nothing.
#[test]
fn no_prompt_opens_in_another_one() {
    for open in ["M-x", "M-x TAB", "C-x C-f", "C-x b", "C-x C-w", "M-g g"] {
        for second in ["M-x", "C-x C-f", "C-x b", "C-x k", "C-x C-c", "M-g g", "C-h t"] {
            let mut session = session();
            session.open(FileId(1), "/b.rs", "");
            session.press(open);
            let before = session.editor.prompt().unwrap().label.clone();
            session.press(second);
            if second == "M-x" {
                assert_eq!(session.editor.prompt().unwrap().label, before, "{open}, then {second}");
            }
            session.press("C-g");
            assert!(session.editor.prompt().is_none(), "{open}, then {second}");
        }
    }
}

/// The complete row of a completion selects it, also below a long name.
#[test]
fn a_click_selects_a_completion_and_a_second_one_accepts_it() {
    let mut session = session();
    session.press("M-x TAB");
    session.write("git-s");
    let chosen = |session: &mut Session| screen(session).documentation.unwrap().chosen;
    let click = |session: &mut Session, at| {
        let effects = session.editor.click_pane(at);
        session.take(effects);
    };
    assert_eq!(chosen(&mut session), Some(0));
    for cell in [0, 79] {
        click(&mut session, Some((1, cell)));
        assert_eq!(chosen(&mut session), Some(1), "cell {cell}");
        session.press("C-p");
    }
    // Below the last completion and on the mode line, a click does nothing.
    click(&mut session, Some((40, 3)));
    click(&mut session, None);
    assert_eq!(chosen(&mut session), Some(0));
    assert_eq!(session.editor.prompt().unwrap().input, "git-s");
    click(&mut session, Some((1, 79)));
    click(&mut session, Some((1, 79)));
    assert_eq!(session.editor.prompt().map(|prompt| prompt.input.clone()), None);
}

#[test]
fn the_line_has_the_rest_of_the_choice_and_its_description() {
    let mut session = session();
    session.press("M-x g i t");
    let hint = screen(&mut session).hint.unwrap();
    assert_eq!((hint.rest.as_str(), hint.place, hint.count), ("-commit", 1, 3));
    assert!(hint.about.starts_with("C-x v c   "), "{}", hint.about);
    session.press("C-n");
    let hint = screen(&mut session).hint.unwrap();
    assert_eq!((hint.rest.as_str(), hint.place, hint.has_pane), ("-stage", 2, false));
    session.press("C-g M-x t e r m");
    assert_eq!(screen(&mut session).hint.unwrap().rest, " \u{2192} open-terminal");
}

#[test]
fn a_prompt_with_choices_shows_when_none_matches() {
    let mut session = session();
    session.open(FileId(1), "/b.rs", "");
    let mut hint = |keys: &str| {
        session.press(keys);
        screen(&mut session).hint
    };
    let none = Some(Hint::default());
    assert_eq!(hint("M-x z z"), none);
    assert_eq!(hint("C-g C-x b z z"), none);
    assert_eq!(hint("C-g C-x C-f z z"), None);
    let with_pane = Some(Hint { has_pane: true, ..Hint::default() });
    assert_eq!(hint("C-g M-x TAB z z"), with_pane);
    // Enter installs a plugin that the list does not contain yet.
    assert_eq!(hint("C-g M-x i n s t a l l RET z i g"), None);
    assert_eq!(hint("!"), none);
}

#[test]
fn a_command_is_found_by_its_name_in_emacs() {
    let mut session = session();
    let mut found = |input: &str| {
        session.press("C-g M-x");
        session.write(input);
        names(&mut session)
    };
    for (alias, name) in [
        ("find-file", "open-file"),
        ("yank", "paste"),
        ("kill-r", "cut"),
        ("scroll-down", "page-up"),
        ("undo-redo", "redo"),
        ("keyboard-quit", "cancel"),
    ] {
        assert_eq!(found(alias)[0], name, "{alias}");
    }
    assert_eq!(found("kill-"), ["close-file", "cut", "copy", "cut-to-end-of-line"]);
    // An alias matches only from its start, and after the commands with the same start.
    assert_eq!(found("ank"), [""; 0]);
    assert_eq!(found("file save"), [""; 0]);
    assert_eq!(found("undo"), ["undo", "redo"]);
    assert_eq!(found("comment-line"), ["comment-lines"]);
    assert_eq!(found("").iter().filter(|name| *name == "paste").count(), 1);
}

#[test]
fn tab_replaces_a_name_in_emacs_with_the_own_one() {
    let mut session = session();
    session.press("M-x s c r o l l - u p TAB");
    assert_eq!(session.editor.prompt().unwrap().input, "page-down");
    session.press("RET");
    assert_eq!(session.remembered, ["page-down"]);
    session.press("M-x y a n");
    assert_eq!(screen(&mut session).hint.unwrap().rest, " \u{2192} paste");
    session.press("RET");
    assert_eq!(session.effects, [Effect::Paste]);
}

#[test]
fn the_first_choice_is_the_one_that_enter_takes() {
    for (keys, name) in [
        ("C-n", "git-stage"),
        ("down", "git-stage"),
        ("right", "git-stage"),
        ("C-p", "git-status"),
        ("C-n C-n", "git-status"),
        ("C-n C-n C-n", "git-commit"),
        ("C-n up", "git-commit"),
        ("C-n left", "git-commit"),
        ("C-n DEL t", "git-commit"),
    ] {
        let mut session = session();
        session.press("M-x g i t");
        session.press(keys);
        assert_eq!(names(&mut session)[0], name, "{keys}");
        session.press("RET");
        assert_eq!(session.remembered[0], name, "{keys}");
    }
}

#[test]
fn the_last_command_comes_first_among_equal_matches() {
    let mut session = session();
    session.editor.set_recent(&["undo", "gone", "select-all"].map(str::to_owned));
    session.press("M-x");
    assert_eq!(names(&mut session)[..2], ["undo", "select-all"]);
    session.press("s");
    assert_eq!(names(&mut session)[0], "select-all");
    session.write("ave-all");
    session.press("RET M-x s");
    assert_eq!(names(&mut session)[..2], ["save-all", "select-all"]);
    session.write("ave");
    assert_eq!(names(&mut session)[..2], ["save", "save-all"]);
    assert_eq!(session.remembered, ["save-all"]);
}

#[test]
fn tab_writes_the_clear_letters_and_then_shows_all_choices() {
    let mut session = session();
    session.press("M-x c u r TAB");
    assert_eq!(session.editor.prompt().unwrap().input, "cursor-");
    assert_eq!(screen(&mut session).documentation, None);
    session.press("TAB");
    let pane = completions(&mut session);
    assert_eq!(pane.lines(), ["cursor-above", "cursor-below"]);
    assert_eq!(pane.details[0], "C-S-up    Adds a cursor on the line above.");
    assert_eq!((pane.detail_cell, pane.chosen, pane.height), (14, Some(0), 8));
    assert_eq!(pane.mode.to_string(), "U:%%-  *Completions*  All  (Completions)");
    session.press("C-n");
    assert_eq!(completions(&mut session).chosen, Some(1));
    session.press("RET");
    assert_eq!(session.remembered, ["cursor-below"]);
    assert_eq!(screen(&mut session).documentation, None);
}

#[test]
fn tab_completes_a_single_choice_from_its_middle() {
    let mut session = session();
    session.press("M-x n - t e r m TAB");
    assert_eq!(session.editor.prompt().unwrap().input, "open-terminal");
    session.press("TAB");
    assert_eq!(screen(&mut session).documentation, None);
}

#[test]
fn the_pane_follows_the_letters_and_the_choice() {
    let mut session = session();
    session.press("M-x TAB");
    let pane = completions(&mut session);
    assert_eq!((pane.lines().len(), pane.mode.part.as_str()), (8, "Top"));
    for _ in 0..8 {
        session.press("C-n");
    }
    let moved = completions(&mut session);
    assert_eq!((moved.chosen, &moved.lines()[0]), (Some(7), &pane.lines()[1]));
    session.editor.scroll_pane(3);
    assert_eq!(completions(&mut session).chosen, Some(4));
    session.press("s a v");
    let pane = completions(&mut session);
    assert_eq!((pane.lines()[0].as_ref(), pane.chosen), ("save", Some(0)));
}

#[test]
fn a_canceled_prompt_closes_its_pane_and_keeps_its_text() {
    let mut session = session();
    session.editor.set_motion(true);
    screen(&mut session);
    session.press("M-x c u r s o r - TAB");
    assert!(screen(&mut session).moves.pane.is_some());
    session.press("C-g");
    let closed = screen(&mut session);
    assert!(closed.moves.pane.is_some() && closed.documentation.is_none());
    assert!(matches!(closed.leaving, Some(Pane::Documentation(pane)) if pane.lines().len() == 2));
    session.press("C-x b");
    assert_eq!(names(&mut session), ["*Completions*"]);
    session.press("RET");
    let pane = completions(&mut session);
    assert!(pane.mode.is_active);
    assert_eq!(pane.lines()[0], "cursor-above  C-S-up    Adds a cursor on the line above.");
    session.press("q x");
    assert_eq!(session.text(), "xone();");
}

#[test]
fn the_pane_of_a_prompt_covers_the_terminal_only_for_a_while() {
    let mut session = with_terminal();
    session.press("M-x TAB");
    let open = screen(&mut session);
    assert!(open.terminal.is_none() && open.documentation.is_some());
    session.press("C-g");
    let closed = screen(&mut session);
    assert!(closed.terminal.unwrap().is_active && closed.leaving.is_none());
}

#[test]
fn a_paste_goes_into_the_prompt() {
    let mut session = session();
    session.press("M-x C-n C-y");
    let effects = session.editor.paste("git\nx");
    session.take(effects);
    assert_eq!(names(&mut session), ["git-commit", "git-stage", "git-status"]);
}

#[test]
fn the_other_panes_are_buffers_with_names() {
    let mut session = with_terminal();
    session.press("C-x o C-h .");
    session.answer(Ok(Answer::Description { title: "fn one()".into(), text: Vec::new() }));
    session.open(FileId(1), "/b.rs", "");
    session.press("C-x b");
    assert_eq!(names(&mut session), ["a.rs", "b.rs", "*terminal*"]);
    session.press("* t RET");
    assert!(screen(&mut session).terminal.unwrap().is_active);
    session.press("C-x b h e l p RET");
    let help = screen(&mut session).documentation.unwrap();
    assert!(help.mode.is_active && help.lines() == ["fn one()"]);
    session.press("q C-x b");
    assert_eq!(names(&mut session), ["a.rs", "*terminal*", "*help*"]);
    session.press("RET");
    assert_eq!(session.editor.name(), "a.rs");
}

#[test]
fn a_text_to_read_closes_for_good() {
    let mut session = with_help();
    session.press("C-x k");
    assert_eq!(screen(&mut session).documentation, None);
    session.press("C-x b");
    assert_eq!(session.editor.message(), "No other file is open");
    assert_eq!(session.text(), "one();");
}

fn calls(session: &Session) -> Vec<&Call> {
    session.calls.iter().map(|request| &request.call).collect()
}

#[test]
fn a_terminal_without_a_program_closes_at_once() {
    let mut session = with_terminal();
    session.calls.clear();
    session.press("C-x k");
    session.answer(Ok(Answer::Program(None)));
    let expected = [Call::Program { terminal: TERMINAL }, Call::EndTerminal { terminal: TERMINAL }];
    assert_eq!(calls(&session), expected.iter().collect::<Vec<_>>());
    session.editor.hear(Event::Ended { terminal: TERMINAL });
    assert_eq!(screen(&mut session).terminal, None);
    assert_eq!(session.editor.prompt(), None);
}

#[test]
fn a_running_program_is_named_and_ends_only_after_a_yes() {
    let mut session = with_terminal();
    session.calls.clear();
    session.press("C-x k y");
    assert_eq!(session.calls.len(), 1);
    session.answer(Ok(Answer::Program(Some("cargo".into()))));
    let label = "cargo is running in the terminal. Stop it? (y/n) ";
    assert_eq!(session.editor.prompt().unwrap().label, label);
    session.press("x n");
    assert_eq!((session.editor.prompt(), session.calls.len()), (None, 1));
    session.press("C-x k");
    session.answer(Ok(Answer::Program(Some("cargo".into()))));
    session.press("y");
    assert_eq!(calls(&session).last(), Some(&&Call::EndTerminal { terminal: TERMINAL }));
}

#[test]
fn a_shell_that_ends_takes_its_question_along() {
    let mut session = with_terminal();
    session.press("C-x k");
    let call = session.last(|call| matches!(call, Call::Program { .. }));
    session.editor.hear(Event::Terminal { terminal: TERMINAL, grid: Grid::default() });
    session.editor.hear(Event::Ended { terminal: TERMINAL });
    assert_eq!(session.editor.prompt(), None);
    session.reply(call, Err(Problem::UnknownTerminal));
    assert_eq!(session.editor.message(), "");
    session.press("x");
    assert_eq!(session.text(), "xone();");
}

#[test]
fn a_canceled_question_about_a_terminal_stays_away() {
    let mut session = with_terminal();
    session.press("C-x k C-g");
    let call = session.last(|call| matches!(call, Call::Program { .. }));
    session.reply(call, Ok(Answer::Program(None)));
    assert!(!calls(&session).contains(&&Call::EndTerminal { terminal: TERMINAL }));
}

#[test]
fn the_kept_choices_have_their_whole_descriptions() {
    let mut session = session();
    session.editor.set_size(20, 40);
    session.press("M-x c u r s o r - TAB C-g C-x b RET");
    let rows = completions(&mut session).lines();
    let above = "cursor-above  C-S-up    Adds a cursor on the line above.";
    assert!(rows.iter().all(|row| row.chars().count() <= 40), "{rows:?}");
    assert!(rows.concat().starts_with(above), "{rows:?}");
    session.editor.set_size(20, 80);
    assert_eq!(completions(&mut session).lines()[0], above);
}

#[test]
fn git_is_asked_whenever_the_keys_go_from_the_terminal_to_a_file() {
    let looks = |session: &Session| {
        session.calls.iter().filter(|request| request.call == Call::Look).count()
    };
    for way in ["click", "end", "C-x o", "C-x b b RET", "C-x C-f / b . r s RET", "C-h . q"] {
        let mut session = session();
        session.open(FileId(1), "/b.rs", "");
        session.press("C-x b RET C-x t");
        session.answer(Ok(Answer::Terminal { terminal: TERMINAL }));
        session.press("l s RET");
        assert_eq!(looks(&session), 0, "{way}");
        match way {
            "click" => {
                let effects = session.editor.click(0, 0, false);
                session.take(effects);
            }
            "end" => {
                let effects = session.editor.hear(Event::Ended { terminal: TERMINAL });
                session.take(effects);
            }
            "C-h . q" => {
                session.press("C-x o C-h .");
                let title = "fn one()".into();
                session.answer(Ok(Answer::Description { title, text: Vec::new() }));
                session.press("C-x b * t e r RET");
                session.calls.clear();
                session.press("C-x b * h RET");
                assert_eq!(looks(&session), 0);
                session.press("q");
            }
            keys => session.press(keys),
        }
        assert_eq!(looks(&session), 1, "{way}");
        session.press("x");
        assert_eq!(looks(&session), 1, "{way}");
    }
}

#[test]
fn the_input_of_a_prompt_has_the_editing_keys_of_a_file() {
    let edited = |keys: &str| {
        let mut session = session();
        session.press("C-x C-w");
        session.write("one two");
        session.press(keys);
        let cursor = screen(&mut session).bottom_cursor.unwrap() - "Save as: ".len();
        (session.editor.prompt().unwrap().input.clone(), cursor)
    };
    for (keys, input, cursor) in [
        ("x", "/one twox", 9),
        ("C-a x", "x/one two", 1),
        ("home x end y", "x/one twoy", 10),
        ("C-a C-k x", "x", 1),
        ("M-b C-k", "/one ", 5),
        ("left left DEL", "/one wo", 5),
        ("C-b C-b C-d", "/one to", 6),
        ("C-b C-f x", "/one twox", 9),
        ("M-DEL", "/one ", 5),
        ("C-DEL S-DEL", "/one", 4),
        ("M-< right M-d", "/ two", 1),
        ("C-left C-right", "/one two", 8),
    ] {
        assert_eq!(edited(keys), (input.to_owned(), cursor), "{keys}");
    }
}

#[test]
fn a_key_sequence_closes_the_prompt_and_runs_its_command() {
    let asked = |session: &mut Session| screen(session).bottom;
    let mut session = Session::new();
    session.open(FileId(1), "/a.rs", "one");
    session.open(FileId(2), "/b.rs", "two");
    session.press("M-x a b C-x");
    assert_eq!(asked(&mut session), "M-x ab");
    session.press("b");
    assert!(asked(&mut session).starts_with("Switch"));
    session.press("a . r s RET");
    assert_eq!(session.text(), "one");
    // An unknown sequence does nothing, and C-g ends an incomplete one.
    session.press("M-x a C-x y");
    assert_eq!(session.editor.message(), "C-x y is undefined");
    session.press("b C-x C-g c");
    assert_eq!(asked(&mut session), "M-x abc");
    session.press("C-g");
    // The letter of a sequence is no answer to a question.
    session.press("x C-x k C-x d");
    assert!(asked(&mut session).starts_with("Dired: "));
    session.press("C-g");
    assert_eq!(session.text(), "xone");
}

#[test]
fn a_cut_in_a_prompt_goes_to_the_clipboard_and_a_paste_to_its_cursor() {
    let mut session = session();
    session.press("C-x C-w a b C-b C-k");
    assert_eq!(session.effects, [Effect::Copy("b".into())]);
    session.press("C-a C-y");
    assert_eq!(session.effects.last(), Some(&Effect::Paste));
    session.editor.paste("x\ty\nz");
    assert_eq!(session.editor.prompt().unwrap().input, "x\ty/a");
    // A tab in the input takes four cells.
    assert_eq!(screen(&mut session).bottom_cursor, Some("Save as: x    y".len()));
}

#[test]
fn an_edit_inside_the_input_looks_for_the_choices_again() {
    let mut session = session();
    session.press("M-x s t a g e right C-a g i t -");
    assert_eq!(session.editor.prompt().unwrap().input, "git-stage");
    assert_eq!(names(&mut session), ["git-stage"]);
    session.press("C-k g TAB");
    assert_eq!(session.editor.prompt().unwrap().input, "git-g");
}

#[test]
fn a_shell_that_ends_takes_the_question_of_quitting_along() {
    let mut session = with_terminal();
    session.press("C-x C-c");
    session.answer(Ok(Answer::Program(Some("vi".into()))));
    assert!(session.editor.prompt().unwrap().label.starts_with("vi is running"));
    session.editor.hear(Event::Ended { terminal: TERMINAL });
    assert_eq!(session.editor.prompt(), None);

    // Before the response, there is no question yet, and the editor quits as usual.
    let mut session = with_terminal();
    session.press("C-x C-c");
    let call = session.last(|call| matches!(call, Call::Program { .. }));
    session.editor.hear(Event::Ended { terminal: TERMINAL });
    session.reply(call, Err(Problem::UnknownTerminal));
    assert_eq!(session.effects.last(), Some(&Effect::Quit));
}
