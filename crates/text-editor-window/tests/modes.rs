//! Tests of a key table with modes. The table is a small one of its own.
#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod session;

use proptest::prelude::*;
use session::Session;
use session::listing::{here, item, line, listing, show};
use session::table::{TABLE, read};
use text_editor_plugin::keys::Cursor;
use text_editor_protocol::{
    Answer, Area, Call, ChangeState, ChangedFile, Event, FileId, Grid, ItemKind, Problem, Project,
    Repository, TerminalId,
};
use text_editor_text::Text;
use text_editor_window::{Command, Contents, Effect, KeyTable, PluginJob, PluginNews, Screen};

fn with_table(mut session: Session) -> Session {
    session.editor.set_key_table(Some(read(TABLE).unwrap()));
    session
}

fn with(text: &str) -> Session {
    with_table(Session::with(text))
}

/// Returns the text of the file with a `|` before the cursor.
fn marked(session: &Session) -> String {
    let document = session.editor.document();
    let (text, at) = (document.text(), document.selections().cursor());
    format!("{}|{}", text.slice(0..at), text.slice(at..text.len()))
}

fn screen(session: &mut Session) -> Screen {
    session.editor.screen(20, 60)
}

/// Returns the mode in the mode line of the file, and its cursor.
fn mode(session: &mut Session) -> (String, Cursor) {
    let screen = screen(session);
    (screen.mode.editing.unwrap_or_default(), screen.cursor)
}

/// Returns the text of the open prompt.
fn prompt(session: &mut Session) -> Option<String> {
    session.editor.prompt().is_some().then(|| screen(session).bottom)
}

fn contents(keys: Vec<KeyTable>) -> Contents {
    Contents { keys, ..Contents::default() }
}

/// Returns the text that the host has after all edits of the window.
fn on_host(session: &Session, start: &str) -> String {
    let mut text = Text::from(start);
    for request in &session.calls {
        if let Call::Edit { change, .. } = &request.call {
            change.apply(&mut text).unwrap();
        }
    }
    text.to_string()
}

/// Moves the focus to another window and back.
fn leave(session: &mut Session) {
    session.editor.set_focus(false);
    session.editor.set_focus(true);
}

fn paste(session: &mut Session, text: &str) {
    let effects = session.editor.paste(text);
    session.take(effects);
}

/// The end of a mode repeats the text for the count, and removes the indentation of an empty line.
#[test]
fn a_cancel_sends_the_changes_at_the_end_of_a_mode() {
    let start = "  one\ntwo";
    for (keys, expected) in [("3 i a b", "ababab  one\ntwo"), ("o", "  one\n\ntwo")] {
        let mut session = with(start);
        session.press(keys);
        session.press("C-g");
        assert_eq!(session.text(), expected);
        assert_eq!(on_host(&session, start), expected, "{keys}");
    }
}

#[test]
fn a_table_changes_the_text_by_its_keys() {
    for (text, keys, expected) in [
        ("one two", "l l", "on|e two"),
        ("one two", "3 l", "one| two"),
        ("one two", "w", "one |two"),
        ("one two", "1 0 l", "one tw|o"),
        ("one two", "f w", "one t|wo"),
        ("one\ntwo", "g e", "one\n|two"),
        ("one two", "i a b ESC", "ab|one two"),
        ("one two", "a a b ESC", "oab|ne two"),
        ("one\ntwo", "o a ESC", "one\n|a\ntwo"),
        ("one two", "R a b DEL ESC", "a|ne two"),
        ("one two", "d w", "|two"),
        ("one two six", "2 d w", "|six"),
        ("one two six", "d 2 w", "|six"),
        ("one two", "l d i w", "| two"),
        ("one\ntwo\nsix", "d d", "|two\nsix"),
        ("one\ntwo\nsix", "2 d d", "|six"),
        ("one two", "c e a ESC", "a| two"),
        ("one two", "3 x", "| two"),
        ("one two six", "v e d", "| two six"),
        ("one two six", "d w u", "|one two six"),
        ("one two six", "d w u U", "|two six"),
        ("one two six", "d w .", "|six"),
        ("one two six", "x 3 .", "|two six"),
        ("one two", "i a ESC l .", "aoa|ne two"),
        ("one two", "\\ d", "d|one two"),
        ("one two", "\\ C-e", "one tw|o"),
        // A key without a meaning ends an operator, and changes nothing.
        ("one two", "d z", "|one two"),
        ("one two", "z", "|one two"),
    ] {
        let mut session = with(text);
        session.press(keys);
        assert_eq!(marked(&session), expected, "{text:?} {keys}");
    }
}

#[test]
fn the_mode_is_in_the_mode_line_and_in_the_shape_of_the_cursor() {
    let mut session = with("one two");
    for (key, tag, cursor) in [
        ("d", "[O]", Cursor::Bar),
        ("w", "[B]", Cursor::Block),
        ("i", "[W]", Cursor::Bar),
        ("ESC", "[B]", Cursor::Block),
        ("R", "[R]", Cursor::Underline),
        ("C-g", "[B]", Cursor::Block),
        ("v", "[G]", Cursor::Bar),
        ("C-g", "[B]", Cursor::Block),
        ("i", "[W]", Cursor::Bar),
        // One command, and then the mode returns.
        ("C-o", "[B]", Cursor::Block),
        ("l", "[W]", Cursor::Bar),
    ] {
        session.press(key);
        assert_eq!(mode(&mut session), (tag.into(), cursor), "{key}");
    }
}

#[test]
fn without_a_table_nothing_has_a_mode() {
    let mut session = Session::with("one two");
    session.press("d w ESC 2 .");
    assert_eq!(marked(&session), "dw2.|one two");
    assert_eq!(mode(&mut session), (String::new(), Cursor::Bar));
    session.press("M-x a");
    assert_eq!(screen(&mut session).bottom, "M-x a");
    assert_eq!(mode(&mut session), (String::new(), Cursor::Bar));
}

#[test]
fn the_other_keys_keep_their_meaning() {
    let mut session = with("one two\nsix");
    session.press("C-n C-e");
    assert_eq!(marked(&session), "one two\nsi|x");
    session.press("C-SPC C-a");
    // The selection of a command has a mode of its own, with the keys for selected text.
    assert_eq!(mode(&mut session).0, "[G]");
    session.press("d");
    assert_eq!((marked(&session).as_str(), mode(&mut session).0.as_str()), ("one two\n|x", "[B]"));
    session.press("z");
    assert_eq!(session.editor.message(), "z is undefined here");
    session.editor.set_formats(false);
    session.press("C-x C-s");
    assert!(session.calls.iter().any(|request| matches!(request.call, Call::Save { .. })));
}

/// An incomplete command is visible, and `C-g` ends it.
#[test]
fn an_operator_waits_for_its_target() {
    let mut session = with("one two");
    session.press("d");
    assert_eq!(
        (session.editor.pending().as_str(), screen(&mut session).bottom.as_str()),
        ("d", "d-")
    );
    session.press("i");
    assert_eq!(screen(&mut session).bottom, "d i-");
    session.press("C-g l");
    assert_eq!((marked(&session).as_str(), session.editor.pending().as_str()), ("o|ne two", ""));
    // Other keys end it too, and keep their own meaning.
    session.press("d C-e l");
    assert_eq!(marked(&session), "one tw|o");
    session.press("i C-x C-g a");
    assert_eq!((marked(&session).as_str(), mode(&mut session).0.as_str()), ("one twa|o", "[W]"));
}

#[test]
fn the_text_of_a_mode_is_one_step_of_undo() {
    let mut session = with("one");
    session.press("i a b DEL c RET ESC x u u");
    assert_eq!(marked(&session), "|one");
    // The arrows start a new one.
    session.press("i a <right> b".replace(['<', '>'], "").as_str());
    session.press("ESC u");
    assert_eq!(session.text(), "aone");
}

/// The keys after a put wait with it for the clipboard, in their order.
#[test]
fn keys_wait_for_the_clipboard() {
    let mut session = with("one two");
    session.press("p x i a");
    assert_eq!(
        (marked(&session).as_str(), session.effects.as_slice()),
        ("|one two", &[Effect::Paste][..])
    );
    paste(&mut session, "X");
    assert_eq!(marked(&session), "oa|ne two");

    // An empty clipboard loses no key.
    let mut session = with("one two");
    session.press("p x");
    let effects = session.editor.paste_nothing();
    session.take(effects);
    assert_eq!(marked(&session), "|ne two");

    // C-g does not wait for a clipboard that never answers, and a late answer changes nothing.
    let mut session = with("one two");
    session.press("p x C-g l");
    paste(&mut session, "X");
    assert_eq!(marked(&session), "o|ne two");
    session.press("p");
    paste(&mut session, "X");
    assert_eq!(marked(&session), "on|Xe two");
}

/// The positions move with the text, and an uppercase letter leads to another file.
#[test]
fn a_position_keeps_its_name() {
    let mut session = with("one two\n  six");
    session.press("w m a h h x ' a");
    assert_eq!(marked(&session), "on |two\n  six");
    session.press("j l m B g g ; B");
    assert_eq!(marked(&session), "on two\n  |six");
    session.press("g g d ' a");
    assert_eq!(marked(&session), "|two\n  six");
    session.open(FileId(1), "/b.txt", "other");
    session.press("l ' a");
    assert_eq!(marked(&session), "o|ther");
    session.press("' B");
    assert_eq!(marked(&session), "two\n  si|x");
    session.press("C-b");
    assert_eq!(marked(&session), "o|ther");
    // An operator does not leave its file.
    session.press("d ' B");
    assert_eq!(marked(&session), "o|ther");
}

#[test]
fn a_far_movement_has_a_way_back() {
    let mut session = with("one\ntwo\nsix");
    session.press("l g e C-b");
    assert_eq!(marked(&session), "o|ne\ntwo\nsix");
    session.press("C-f");
    assert_eq!(marked(&session), "one\ntwo\n|six");
    session.press("' '");
    assert_eq!(marked(&session), "o|ne\ntwo\nsix");
    session.press("' '");
    assert_eq!(marked(&session), "one\ntwo\n|six");
}

#[test]
fn the_last_selection_and_the_last_text_return() {
    let mut session = with("one two six");
    session.press("w v e ESC g g V");
    assert_eq!(mode(&mut session).0, "[G]");
    session.press("d");
    assert_eq!(marked(&session), "one | six");
    session.press("i a ESC g g I b ESC");
    assert_eq!(marked(&session), "one ab| six");
}

/// The search of the editor is the target of a movement and of an operator.
#[test]
fn a_search_is_a_movement() {
    for (text, keys, expected) in [
        ("one two one two", "/ t w o RET", "one |two one two"),
        ("one two one two", "/ o n e RET", "one two |one two"),
        ("one two one two", "2 / t w RET", "one two one |two"),
        ("one two one two", "C-e ? t w RET", "one two one |two"),
        ("one two one two", "C-e ? t w RET n", "one |two one two"),
        ("one two one two", "C-e ? t w RET n N", "one two one |two"),
        // Empty input stands for the last search, in the new direction.
        ("one two one two", "/ t w RET ? RET", "one two one |two"),
        ("a.b axb a.b", "/ a . b RET", "a.b axb |a.b"),
        // M-r is the key of the search for a regular expression, and it stays for the next one.
        ("a.b axb a.b", "/ M-r a . b RET n n", "|a.b axb a.b"),
        ("one two one two", "d / t w RET", "|two one two"),
        ("one two one two", "d / t w RET .", "|two"),
        ("one two one two", "w c / o n RET x ESC", "one x|one two"),
        ("one two one two", "d 2 / t w RET", "|two"),
        ("one two one two", "C-e d ? t w RET", "one two one |o"),
        ("one two one two", "v / t w RET d", "|wo one two"),
        // Without a match, nothing changes.
        ("one two", "w d / x RET", "one |two"),
        ("one two", "w d / o n ESC l", "one t|wo"),
        ("one two", "w d / o n C-g l", "one t|wo"),
        ("one two", "w d / o n C-e", "one tw|o"),
        ("one two", "i C-o / t RET x", "one x|two"),
        ("one two", "i C-o / t ESC x", "x|one two"),
        ("one two", "/ t C-e", "one tw|o"),
        ("two one two", "/ T RET", "|two one two"),
        ("one two", "n", "|one two"),
        ("one two", "/ t RET ' '", "|one two"),
        ("one one-two onetwo one", "*", "one |one-two onetwo one"),
        ("one one-two onetwo one", "* n", "one one-two onetwo |one"),
        ("one one-two onetwo one", "2 *", "one one-two onetwo |one"),
        ("one One one", "l *", "one One |one"),
        ("one One one", "C-e #", "|one One one"),
        ("one two one", "* # #", "one two |one"),
        ("  (a) a", "*", "  (a) |a"),
        ("== a ==", "d *", "|a =="),
        ("  ", "*", "|  "),
        ("one two one", "d * n", "|one"),
    ] {
        let mut session = with(text);
        session.press(keys);
        assert_eq!(marked(&session), expected, "{keys}");
    }
}

#[test]
fn a_search_tells_its_result() {
    let mut session = with("one two one");
    session.press("*");
    assert_eq!(session.editor.message(), "");
    session.press("*");
    assert_eq!(session.editor.message(), "The search continued at the start");
    session.press("N");
    assert_eq!(session.editor.message(), "The search continued at the end");
    session.press("/ x RET");
    assert_eq!(session.editor.message(), "No match for x");
    let mut session = with("one two one");
    session.press("n");
    assert_eq!(session.editor.message(), "No earlier search");
}

/// Returns the line of the cursor and the first visible line, counted from 1.
fn lines(session: &mut Session) -> (usize, usize) {
    let line = session
        .editor
        .document()
        .text()
        .place(session.editor.document().selections().cursor())
        .line;
    (line + 1, screen(session).top + 1)
}

/// A scroll by a part of the view moves the cursor as far as the text.
#[test]
fn the_view_scrolls_with_the_cursor() {
    let text: Vec<_> = (1..=100).map(|line| format!("  line {line}")).collect();
    let mut session = with(&text.join("\n"));
    let height = screen(&mut session).rows.len();
    assert_eq!(height, 20);
    for (keys, expected) in [
        ("C-d", (11, 11)),
        ("j C-d", (22, 21)),
        ("C-u", (12, 11)),
        ("C-u C-u", (1, 1)),
        ("3 C-d", (4, 4)),
        ("C-v", (22, 22)),
        ("2 C-v", (58, 58)),
        ("2 M-v", (22, 22)),
        // The cursor only moves if its line would not be visible.
        ("J", (23, 23)),
        ("5 K", (23, 18)),
        ("1 0 K", (23, 8)),
        ("1 0 K", (20, 1)),
        ("T", (20, 20)),
        ("Z", (20, 11)),
        ("B", (20, 1)),
        ("T L", (39, 20)),
        ("H", (20, 20)),
        ("g e L g g L", (20, 1)),
        ("T", (20, 20)),
        ("M", (29, 20)),
        ("3 H", (22, 20)),
        ("3 L", (37, 20)),
        // The last page stays full, but the cursor goes on.
        ("g e C-d", (100, 81)),
        ("9 k C-d", (100, 81)),
        ("g g C-d v C-d d", (11, 11)),
        ("g g C-d", (11, 11)),
    ] {
        session.press(keys);
        assert_eq!(lines(&mut session), expected, "{keys}");
    }
    let count = session.editor.document().text().line_count();
    session.press("d L");
    assert_eq!(session.editor.document().text().line_count(), count - 20);

    // A key can arrive before the first drawing.
    let mut session = with("one\ntwo");
    session.press("T Z B M C-d J");
    assert_eq!(marked(&session), "one\n|two");
}

/// `M-x` accepts the short names of the table, a line number, and a path after a name.
#[test]
fn a_table_has_short_names_for_commands() {
    let mut session = with("one\ntwo\nsix");
    session.press(": 2 RET");
    assert_eq!(marked(&session), "one\n|two\nsix");
    session.press("' '");
    assert_eq!(marked(&session), "|one\ntwo\nsix");
    session.press(&format!(": {}RET", "9 ".repeat(19)));
    assert_eq!(marked(&session), "one\ntwo\n|six");
    session.press(": e SPC b / c . t x t RET");
    session.last(|call| matches!(call, Call::Open { path, .. } if path.ends_with("b/c.txt")));
    session.press("C-g : q u i t RET");
    assert_eq!(session.effects, [Effect::Quit]);
    session.press(": w");
    assert_eq!(session.editor.offers()[0].0, "save");
    // Without a table, the short names have no meaning.
    let mut session = Session::with("one\ntwo");
    session.press("M-x 2 RET");
    assert_eq!(session.editor.message(), "No command matches 2");
}

/// The editor closes only after the file is saved, and it asks about the other files.
#[test]
fn a_file_is_saved_before_the_editor_closes() {
    let mut session = with("one");
    session.editor.set_formats(false);
    session.press("x : x RET");
    assert!(matches!(session.calls.last().unwrap().call, Call::Save { .. }));
    assert!(!session.effects.contains(&Effect::Quit));
    session.effects.clear();
    session.answer(Ok(Answer::Done));
    assert_eq!(session.effects, [Effect::Quit]);

    // A failed save keeps the editor open.
    let mut session = with("one");
    session.editor.set_formats(false);
    session.press("x : x RET");
    session.effects.clear();
    session.answer(Err(Problem::System("The disk is full".into())));
    assert_eq!(
        (session.effects.as_slice(), session.editor.message()),
        (&[][..], "The disk is full")
    );

    let mut session = with("one");
    session.editor.set_formats(false);
    session.press("x");
    session.open(FileId(1), "/b.rs", "two");
    session.press("x : x RET");
    session.answer(Ok(Answer::Done));
    assert_eq!(prompt(&mut session).as_deref(), Some("a.rs is not saved. Quit anyway? (y/n) "));
    // Without a change, nothing is saved.
    let mut session = with("one");
    session.press(": x RET");
    assert_eq!(session.effects, [Effect::Quit]);
}

#[test]
fn recorded_keys_run_again() {
    for (text, keys, expected) in [
        ("a b c d e", "q a x w q Q a", "  |c d e"),
        ("a b c d e", "q a x w q 2 Q a", "   |d e"),
        ("a b c d e", "q a x w q Q a Q Q", "   |d e"),
        // An uppercase letter continues a macro.
        ("a b c d e", "q a x q l q A l q Q a", " bc| d e"),
        // A search belongs to the macro, but a prompt ends it.
        ("a b a c", "q a C-s b RET x q C-a Q a", "a b| c"),
        ("a b c", "q a x M-x r i g h t RET x q u u Q a", "| b c"),
        // The keys wait for the clipboard in their order.
        ("a b c", "q a x l p q Q a", " b c|a"),
        // A movement that is not possible ends all repetitions.
        ("a b\nc d", "q a x l q 9 Q a", "| \nc d"),
        ("a\nb\nc\nd\n", "q a x j q 9 Q a", "\n\n\n|\n"),
        // A macro can run itself.
        ("a\nb\nc\nd\n", "q a q q a x j Q a q Q a", "\n\n\n|\n"),
        ("a b c", "Q z x", "| b c"),
    ] {
        let mut session = with(text);
        session.press(keys);
        assert_eq!(marked(&session), expected, "{keys}");
    }
}

#[test]
fn a_recording_is_visible_until_its_end() {
    let mut session = with("a b c");
    session.press("q a l");
    assert_eq!(screen(&mut session).bottom, "Recording the macro a");
    session.press("q");
    assert_eq!(screen(&mut session).bottom, "Recorded the macro a");
    session.press("Q z");
    assert_eq!(screen(&mut session).bottom, "No macro has the name z");
}

/// The keys after a recorded one can fit only to what the user saw then.
#[test]
fn a_macro_answers_no_question() {
    // The file is saved during the recording, and it has changes later.
    let mut session = with("one two");
    session.press("q a C-x k n q");
    assert_eq!(prompt(&mut session), None);
    let mut session = with("one two");
    session.press("q a C-c y l q");
    session.press("C-x v a");
    session.answer(Err(not_trusted()));
    screen(&mut session);
    session.calls.clear();
    session.press("Q a");
    assert_eq!((marked(&session).as_str(), session.calls.len()), ("o|ne two", 0));
    session.press("C-c y");
    session.last(|call| matches!(call, Call::Trust { .. }));

    let mut session = with("one two");
    session.press("q a C-x C-c x q x Q a");
    assert!(prompt(&mut session).unwrap().contains("Quit anyway?"));
    session.press("n");
    assert_eq!((prompt(&mut session), session.text().as_str()), (None, "e two"));

    // The terminal was closed during the recording.
    let mut session = with("one two");
    session.press("q a C-x o x q");
    open_terminal(&mut session);
    session.press("Q a");
    assert_eq!((session.calls.len(), session.text().as_str()), (0, "ne two"));

    // The text of the clipboard would arrive later.
    let mut session = with("one two");
    session.press("q a C-y x q");
    session.effects.clear();
    session.press("Q a");
    assert_eq!(session.editor.message(), "A macro cannot run paste");
    assert_eq!((session.effects.as_slice(), session.text().as_str()), (&[][..], "ne two"));
}

/// The keys that the user types behind a macro are not a part of it.
#[test]
fn a_macro_that_waits_keeps_apart_from_typed_keys() {
    let mut session = with("one two");
    session.press("q a p h q");
    paste(&mut session, "1");
    leave(&mut session);
    session.press("Q a C-y");
    paste(&mut session, "2");
    assert_eq!((marked(&session).as_str(), session.editor.message()), ("|o21ne two", ""));
    paste(&mut session, "3");
    assert_eq!(session.text(), "3o21ne two");

    // A recording has no keys that were typed after its end.
    leave(&mut session);
    session.press("q b p h q l");
    paste(&mut session, "4");
    session.press("Q b x");
    assert_eq!(marked(&session), "3o|421ne two");

    // A question ends the macro before its next key.
    let mut session = with("one two");
    session.press("q a p C-c y q");
    paste(&mut session, "1");
    leave(&mut session);
    session.press("u C-x v a Q a");
    session.answer(Err(not_trusted()));
    session.calls.clear();
    paste(&mut session, "2");
    screen(&mut session);
    let is_answered = |session: &Session| {
        session.calls.iter().any(|request| matches!(request.call, Call::Trust { .. }))
    };
    assert!(!is_answered(&session));
    session.press("C-c y");
    assert!(is_answered(&session));
}

/// The text of all keys of a macro counts, because the history keeps it.
#[test]
fn a_macro_inserts_no_more_than_a_file_can_have() {
    let mut session = with("one two");
    session.press("p");
    paste(&mut session, &"x".repeat(100_000_000));
    session.press("q a p u q 9 Q a");
    assert_eq!(session.editor.message(), "The text would be too large for a file");
}

/// The user can copy a text in another program.
#[test]
fn the_clipboard_is_read_again_after_the_window_had_no_focus() {
    let mut session = with("one two");
    session.press("x p");
    assert!(!session.effects.contains(&Effect::Paste));
    leave(&mut session);
    session.press("p");
    paste(&mut session, "new");
    assert_eq!(session.text(), "nonewe two");
}

/// A macro that runs itself and always works would never end.
#[test]
fn a_macro_has_a_limit() {
    let mut session = with("ab");
    session.press("q a l h Q a q Q a");
    let message = session.editor.message().to_owned();
    assert!(message.starts_with("The macro ended after "), "{message}");
    session.press("C-g l");
    assert_eq!(session.editor.message(), "");
}

#[test]
fn a_register_keeps_its_text_beside_the_clipboard() {
    let mut session = with("one two");
    session.press("\" a d w");
    assert_eq!((marked(&session).as_str(), session.effects.as_slice()), ("|two", &[][..]));
    session.press("x");
    assert_eq!(session.effects, [Effect::Copy("t".into())]);
    session.press("\" a p");
    assert_eq!((marked(&session).as_str(), session.effects.len()), ("wone| o", 1));
}

#[test]
fn a_selection_of_the_mouse_has_the_mode_for_selections() {
    let mut session = with("one two");
    session.editor.click(0, 6, false);
    session.editor.click(0, 9, true);
    assert_eq!(mode(&mut session).0, "[G]");
    session.editor.click(0, 6, false);
    assert_eq!(mode(&mut session).0, "[B]");
}

#[test]
fn a_prompt_has_modes_of_its_own() {
    let mut session = with("one two");
    session.press("M-x a b");
    assert_eq!(
        (prompt(&mut session).as_deref(), mode(&mut session).0.as_str()),
        (Some("M-x ab"), "[W]")
    );
    session.press("ESC h x h");
    assert_eq!(
        (prompt(&mut session).as_deref(), mode(&mut session).0.as_str()),
        (Some("M-x b"), "[P]")
    );
    assert_eq!(session.effects, [Effect::Copy("a".into())]);
    // A letter without a meaning is no text here.
    session.press("z i c");
    assert_eq!(prompt(&mut session).as_deref(), Some("M-x cb"));
    session.press("ESC ESC");
    assert_eq!((prompt(&mut session), mode(&mut session).0.as_str()), (None, "[B]"));
    // The next prompt starts with its first mode again, and C-g closes it in each mode.
    session.press("M-x ESC");
    assert_eq!(mode(&mut session).0, "[P]");
    session.press("C-g M-x a");
    assert_eq!(prompt(&mut session).as_deref(), Some("M-x a"));
    session.press("C-g");
    assert_eq!((prompt(&mut session), session.text().as_str()), (None, "one two"));
}

#[test]
fn a_question_and_a_search_take_their_keys_as_before() {
    let mut session = with("one two");
    session.press("C-s w o RET");
    assert_eq!((marked(&session).as_str(), mode(&mut session).0.as_str()), ("one tw|o", "[B]"));
}

/// The keys of the listing come before those that the mode offers after them.
#[test]
fn a_listing_keeps_its_keys() {
    let mut session = with_table(listing());
    let first = here(&session);
    assert_eq!(mode(&mut session).0, "[V]");
    session.press("j j k");
    assert_ne!(here(&session), first);
    session.press("d");
    assert!(screen(&mut session).rows.iter().any(|row| line(row).starts_with('D')));
    // The mode has another meaning for `g`, and two ways to the one of the listing.
    for keys in ["g r", "\\ g"] {
        session.calls.clear();
        session.press(keys);
        assert!(session.calls.iter().any(|request| matches!(request.call, Call::List { .. })));
        assert_eq!(mode(&mut session).0, "[V]");
    }
    // The names are text while the user edits them.
    session.press("C-x C-q");
    assert_eq!(mode(&mut session).0, "[B]");
    session.press("C-g");
    show(&mut session, "/other", vec![item("a", ItemKind::File, 1, 0)]);
    assert_eq!(mode(&mut session).0, "[V]");
}

/// The mode moves the cursor and selects lines, and all other keys are those of the view.
#[test]
fn the_git_view_keeps_its_keys() {
    let mut session = with("text");
    let new = |path: &str| ChangedFile {
        area: Area::Untracked,
        path: path.into(),
        state: ChangeState::New,
        id: 1,
        diff: None,
    };
    session.press("C-x g");
    let files = vec![new("a"), new("b")];
    session.answer(Ok(Answer::Repository(Box::new(Repository { files, ..Repository::default() }))));
    assert_eq!(mode(&mut session).0, "[V]");
    assert_eq!(session.editor.name(), "*git*");
    session.press("j j j s");
    let staged = |session: &Session| match &session.calls.last().unwrap().call {
        Call::Arrange { parts, .. } => parts.iter().map(|part| part.path.clone()).collect(),
        other => vec![format!("{other:?}")],
    };
    assert_eq!(staged(&session), ["a"]);
    session.press("\\ k");
    assert_eq!(prompt(&mut session).as_deref(), Some("Move a to the recycle bin? (y/n) "));
    session.press("n g r");
    let last = &session.calls.last().unwrap().call;
    assert!(matches!(last, Call::Repository { .. }), "{last:?}");
}

/// The text of the page names the keys that work.
#[test]
fn the_list_of_the_plugins_shows_the_keys_of_the_mode() {
    let mut session = with("one two");
    let effects = session.editor.run(Command::ListPlugins);
    session.take(effects);
    let keys = |session: &mut Session| screen(session).rows.iter().map(line).collect::<String>();
    assert!(keys(&mut session).contains("g r  show versions on GitHub"));
    session.effects.clear();
    session.press("j g r");
    assert!(matches!(session.effects[..], [Effect::Plugins(PluginJob::Download(_))]));
    session.editor.set_key_table(None);
    assert!(keys(&mut session).contains("g    show versions on GitHub"));
}

#[test]
fn the_terminal_receives_all_its_keys() {
    let mut session = with("one two");
    session.press("C-x t");
    let terminal = TerminalId(1);
    session.answer(Ok(Answer::Terminal { terminal }));
    session.hear(Event::Terminal { terminal, grid: Grid::default() });
    session.calls.clear();
    session.press("d w ESC");
    let typed = session.calls.iter().filter_map(|request| match &request.call {
        Call::Type { bytes, .. } => Some(bytes.as_slice()),
        _ => None,
    });
    assert_eq!(typed.collect::<Vec<_>>().concat(), b"dw\x1b");
    assert_eq!(screen(&mut session).mode.editing, None);
    session.press("C-x o l");
    assert_eq!((marked(&session).as_str(), mode(&mut session).0.as_str()), ("o|ne two", "[B]"));
}

/// The usual keys return at once, and nothing of the last command stays.
#[test]
fn a_removed_table_leaves_the_usual_keys() {
    for keys in ["", "2", "d", "2 d i", "v l", "i a", "\" a", "g", "i C-o"] {
        let mut session = with("one two");
        if !keys.is_empty() {
            session.press(keys);
        }
        let text = session.text();
        let news = PluginNews::Active {
            plugins: Vec::new(),
            contents: contents(Vec::new()),
            message: String::new(),
        };
        let effects = session.editor.hear_plugins(news);
        session.take(effects);
        assert_eq!(mode(&mut session), (String::new(), Cursor::Bar), "{keys}");
        assert_eq!((session.editor.pending(), session.text()), (String::new(), text), "{keys}");
        session.press("C-a w");
        assert!(session.text().starts_with('w'), "{keys} {}", session.text());
        session.press("C-/");
        assert!(!session.text().starts_with('w'), "{keys} {}", session.text());
    }
}

/// The keys that wait for the clipboard are typed then with their usual meaning.
#[test]
fn a_table_that_is_removed_while_keys_wait_loses_none_of_them() {
    let mut session = with("one two");
    session.press("p a b");
    session.editor.set_key_table(None);
    paste(&mut session, "X");
    // The cursor is on the last character of the text, as after the put of the table.
    assert_eq!(session.text(), "oabXne two");
}

#[test]
fn a_new_version_of_a_table_works_at_once() {
    let mut session = with("one two");
    let new = read(&TABLE.replace("\"[B]\"", "\"[N]\"")).unwrap();
    session.editor.hear_plugins(PluginNews::Contents(contents(vec![new])));
    assert_eq!(mode(&mut session).0, "[N]");
}

#[test]
fn a_table_is_selected_by_its_name() {
    let mut session = Session::with("one two");
    session.press("M-x");
    session.write("select-keys");
    session.press("RET");
    assert_eq!(session.effects, [Effect::Plugins(PluginJob::Contents)]);
    let news = PluginNews::Contents(contents(vec![read(TABLE).unwrap()]));
    session.editor.hear_plugins(news);
    let offers: Vec<_> = session.editor.offers().into_iter().map(|(name, _)| name).collect();
    assert_eq!(offers, ["plain", "keys"]);
    session.effects.clear();
    session.press("k RET");
    let kept = |id: Option<&str>| Effect::Plugins(PluginJob::KeepKeys(id.map(str::to_owned)));
    assert_eq!(session.effects, [kept(Some("keys"))]);
    assert_eq!(mode(&mut session).0, "[B]");
    let effects = session.editor.run(Command::SelectKeys);
    session.take(effects);
    session.effects.clear();
    session.press("p l a i n RET");
    assert_eq!(session.effects, [kept(None)]);
    assert_eq!(mode(&mut session).0, "");
}

/// Asserts that a change of the table is refused with the line of the change.
fn assert_refused(old: &str, new: &str, message: &str) {
    let line = TABLE[..TABLE.find(old).unwrap()].matches('\n').count() + 1;
    let told = read(&TABLE.replacen(old, new, 1)).err().unwrap_or_default();
    assert!(told.starts_with(&format!("line {line} of its keys: {message}")), "{told}");
}

/// The keys of a table name commands and keys that only the window knows.
#[test]
fn a_table_with_an_unknown_key_or_command_is_refused() {
    for (old, new, message) in [
        ("\"undo\"", "\"undoo\"", "\"undoo\" is not a step or a command"),
        ("\"u\" =", "\"C-\" =", ""),
        ("press g", "press gg", "\"gg\" is not a key"),
    ] {
        assert_refused(old, new, message);
    }
    assert!(read(TABLE).is_ok());
    let message = "\"undo\" is already the name of a command";
    assert_refused("w = \"save\"", "undo = \"save\"", message);
}

/// Returns a session where the key `u` has these steps, also in a prompt.
fn with_steps(text: &str, steps: &str) -> Session {
    let mut session = Session::with(text);
    let table = TABLE.replacen("\"u\" = \"undo\"", &format!("\"u\" = {steps}"), 1);
    session.editor.set_key_table(Some(read(&table).unwrap()));
    session
}

fn open_terminal(session: &mut Session) {
    session.press("C-x t");
    let terminal = TerminalId(1);
    session.answer(Ok(Answer::Terminal { terminal }));
    session.hear(Event::Terminal { terminal, grid: Grid::default() });
    session.press("C-x o");
    session.calls.clear();
}

fn not_trusted() -> Problem {
    let project = Project { folder: "/work".into(), has_subfolders: true };
    Problem::NotTrusted { project, program: "Git".into() }
}

/// A plugin with only a table needs no approval, so its keys must not give one.
#[test]
fn a_table_cannot_run_a_command_that_only_the_user_can_run() {
    for command in [
        "answer-yes",
        "answer-no",
        "trust-folder",
        "plugins-install",
        "plugins-restore",
        "dired-finish-names",
        "commit-finish",
        "paste",
        "run-code",
        "run-test",
        "run-tests",
    ] {
        let message = format!("only the user can run {command:?}");
        assert_refused("\"undo\"", &format!("{command:?}"), &message);
        assert_refused("\"undo\"", &format!("[\"go down\", {command:?}]"), &message);
    }
    for steps in ["[\"press C-c\", \"press y\"]", "[\"go down\", \"press g\"]"] {
        assert_refused("\"undo\"", steps, "press has to be the only step of a key");
    }
}

#[test]
fn a_table_cannot_hide_the_keys_for_an_answer() {
    for (key, kept) in [
        ("C-g", "C-g"),
        ("g C-g", "C-g"),
        ("C-c y", "C-c y"),
        ("C-c", "C-c y"),
        ("C-c CHAR", "C-c y"),
        ("C-c n", "C-c n"),
        ("M-x", "M-x"),
        ("M-x a", "M-x"),
    ] {
        let message = format!("{kept} has the same meaning with any table");
        assert_refused("\"u\" =", &format!("\"{key}\" ="), &message);
    }
    for keys in ["", "i", "v", "d"] {
        let mut session = with("one two");
        session.press("C-x v a");
        session.answer(Err(not_trusted()));
        screen(&mut session);
        if !keys.is_empty() {
            session.press(keys);
        }
        screen(&mut session);
        session.press("C-c y");
        session.last(|call| matches!(call, Call::Trust { .. }));
    }
}

/// Only the user fills in a prompt that a key has opened, and confirms it.
#[test]
fn the_steps_of_a_key_end_at_a_prompt() {
    for steps in [
        r#"["delete right", "go-to-line", "put-after", "new-line", "delete right"]"#,
        r#"["change right", "go-to-line", "mode write", "delete-left"]"#,
    ] {
        let mut session = with_steps("one two\nthree", steps);
        session.press("\" a y w u");
        assert_eq!(prompt(&mut session).as_deref(), Some("Go to line: "), "{steps}");
        assert_eq!(session.text(), "ne two\nthree", "{steps}");
        session.press("C-g");
        assert_eq!(mode(&mut session).0, "[B]");
        // A repeat ends there too.
        session.press(".");
        assert_eq!(prompt(&mut session).as_deref(), Some("Go to line: "), "{steps}");
        session.press("C-g");
        assert_eq!(
            (marked(&session).as_str(), mode(&mut session).0.as_str()),
            ("|e two\nthree", "[B]")
        );
    }
    // The same holds for the steps after an operator that has waited for its target.
    let mut session =
        with_steps("one two", r#"["delete", "go-to-line", "new-line", "delete right"]"#);
    session.press("u w");
    assert_eq!(prompt(&mut session).as_deref(), Some("Go to line: "));
    assert_eq!(session.text(), "two");
}

#[test]
fn no_key_of_a_table_confirms_a_prompt() {
    for steps in [r#""new-line""#, r#""press RET""#] {
        let mut session = with_steps("one\ntwo", steps);
        session.press("M-g g 2 ESC u");
        assert_eq!(prompt(&mut session).as_deref(), Some("Go to line: 2"), "{steps}");
        assert_eq!(marked(&session), "|one\ntwo");
        session.press("RET");
        assert_eq!((prompt(&mut session), marked(&session).as_str()), (None, "one\n|two"));
    }
}

#[test]
fn the_steps_of_a_key_end_at_the_terminal() {
    for command in ["open-terminal", "other-pane"] {
        let mut session = with_steps("one two", &format!("[{command:?}, \"delete right\"]"));
        open_terminal(&mut session);
        session.press("u");
        assert_eq!((session.calls.len(), session.text().as_str()), (0, "one two"), "{command}");
        session.press("C-x o x");
        assert_eq!(session.text(), "ne two");
    }
}

/// `press` stands for a key of a listing or a view. Other keys can start a sequence or answer.
#[test]
fn a_table_presses_only_the_keys_of_a_view() {
    for key in ["RET", "x", "C-x", "C-c", "C-/"] {
        let mut session = with_steps("one two", &format!("\"press {key}\""));
        session.press("x u");
        assert_eq!(screen(&mut session).bottom, format!("{key} is undefined here"));
        session.press("x");
        assert_eq!(session.text(), "e two", "{key}");
    }
    // The key for the previous version of a plugin asks no question, so it is only for the user.
    let mut session = Session::with("one two");
    let table = TABLE.replace("press g", "press r");
    session.editor.set_key_table(Some(read(&table).unwrap()));
    let effects = session.editor.run(Command::ListPlugins);
    session.take(effects);
    session.press("j g r");
    assert_eq!(screen(&mut session).bottom, "r is undefined here");
}

/// The mode for one command ends with each complete key sequence, also with one that the mode does
/// not have.
#[test]
fn one_command_in_another_mode_is_one_key_sequence() {
    for (keys, expected) in [
        ("l", "[W]"),
        ("2 l", "[W]"),
        ("\" a x", "[W]"),
        ("d w", "[W]"),
        ("d z", "[W]"),
        ("z", "[W]"),
        ("2 z", "[W]"),
        ("C-z", "[W]"),
        ("C-x C-s", "[W]"),
        ("C-x z", "[W]"),
        ("g z", "[W]"),
        ("\\ d", "[W]"),
        ("M-x C-g", "[W]"),
        ("M-g g 1 RET", "[W]"),
        ("C-x t C-x o", "[W]"),
        ("C-s C-g", "[W]"),
        ("v", "[G]"),
        ("C-g", "[B]"),
        // The command is not complete here.
        ("2", "[B]"),
        ("\" a", "[B]"),
        ("d", "[O]"),
        ("g", "[B]"),
        ("C-x", "[B]"),
    ] {
        let mut session = with("one two");
        session.press("i a C-o");
        session.press(keys);
        assert_eq!(mode(&mut session).0, expected, "{keys}");
    }
    // The text after the command is a new change.
    let mut session = with("one two");
    session.press("i a C-o C-e b ESC .");
    assert_eq!(session.text(), "aone twobb");
    session.press("u u");
    assert_eq!(session.text(), "aone two");
    // A click is a command too.
    session.press("i C-o");
    session.editor.click(0, 0, false);
    assert_eq!(mode(&mut session).0, "[W]");
    // The prompt has the mode for its own command.
    let mut session = with_steps("one two", "\"once prompt-write\"");
    session.press("M-x a b ESC h h u c");
    assert_eq!(prompt(&mut session).as_deref(), Some("M-x cab"));
    assert_eq!(mode(&mut session).0, "[P]");
}

/// A click leaves the place where an operator waits for its target.
#[test]
fn a_click_ends_an_operator() {
    let mut session = with("one two");
    open_terminal(&mut session);
    session.press("2 d");
    session.take_click(0, 0);
    session.press("w C-x o w");
    assert_eq!((marked(&session).as_str(), mode(&mut session).0.as_str()), ("one |two", "[B]"));
    session.press("d");
    session.editor.click(0, 0, false);
    session.press("w");
    assert_eq!(marked(&session), "one |two");
}

/// A count can repeat a long text until it no longer fits into a file or into the memory.
#[test]
fn a_count_does_not_make_a_text_that_is_too_large() {
    let long = "x".repeat(3000);
    let lines = "x\n".repeat(3000);
    let told = "The text would be too large for a file";
    for (text, keys, pasted) in [
        ("one two", "9 9 9 9 9 p", long.as_str()),
        ("one two", "9 9 9 9 9 p", lines.as_str()),
        ("one two", "v l 9 9 9 9 9 p", long.as_str()),
        ("one two", "9 9 9 9 9 9 9 9 9 9 9 9 9 9 9 9 9 9 9 9 9 9 9 p", long.as_str()),
        (lines.as_str(), "v g e 9 9 9 9 9 >", ""),
    ] {
        let mut session = with(text);
        session.press(keys);
        if !pasted.is_empty() {
            paste(&mut session, pasted);
        }
        assert_eq!((session.editor.message(), session.text().as_str()), (told, text), "{keys}");
        session.press("C-g x");
        assert_eq!(session.text().len(), text.len() - 1);
    }

    // The typed text itself stays.
    let mut session = with("one two");
    session.press("9 9 9 9 9 i");
    session.write(&long);
    session.press("ESC");
    let once = format!("{long}one two");
    assert_eq!((session.editor.message(), session.text().as_str()), (told, once.as_str()));
    session.press("9 9 9 9 9 .");
    assert_eq!((session.editor.message(), session.text().len()), (told, once.len() + long.len()));
    // Each cursor adds the text.
    let mut session = with("one\ntwo\nsix");
    session.press("C-S-down C-S-down 5 0 0 0 0 i");
    session.write(&"x".repeat(2000));
    session.press("ESC");
    assert_eq!((session.editor.message(), session.text().len()), (told, 11 + 3 * 2000));
}

/// The keys of the table and some of the usual ones.
const KEYS: &[&str] = &[
    "h", "l", "j", "k", "w", "e", "g", "f", "i", "a", "o", "R", "v", "\\", "d", "c", "y", "x", "p",
    "\"", ".", "u", "U", "ESC", "2", "DEL", "RET", "C-o", "C-n", "C-SPC", "C-k", "C-d", "/", "?",
    "n", "N", "*", "#", "m", "'", ";", "V", "I", "H", "L", "J", "K", "Z", "B", "C-u", "C-v", "C-b",
    "C-f", "q", "Q", "M-r", "9",
];

proptest! {
    /// Whatever the user types, `C-g` leads back to the first mode, and all changes can be undone.
    #[test]
    fn each_sequence_ends_with_a_cancel(
        keys in proptest::collection::vec(0..KEYS.len(), 0..12),
        text in "[ab .(\n]{0,20}",
    ) {
        let mut session = with(&text);
        for key in &keys {
            session.press(KEYS[*key]);
            if session.effects.contains(&Effect::Paste) {
                session.effects.clear();
                paste(&mut session, "x\n");
            }
            let document = session.editor.document();
            prop_assert!(document.selections().cursor() <= document.text().len());
            prop_assert_eq!(on_host(&session, &text), session.text());
            screen(&mut session);
        }
        // The first one can end only a key sequence.
        session.press("C-g C-g");
        prop_assert_eq!(mode(&mut session).0, "[B]");
        for _ in 0..40 {
            session.press("u");
        }
        prop_assert_eq!(on_host(&session, &text), session.text());
        prop_assert_eq!(session.text(), text);
    }
}
