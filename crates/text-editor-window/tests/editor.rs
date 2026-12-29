#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

use std::time::Duration;

use text_editor_protocol::{Answer, Call, FileId, Problem, Reply, Request};
use text_editor_window::{Command, Editor, Effect, Key};

struct Session {
    editor: Editor,
    calls: Vec<Request>,
    effects: Vec<Effect>,
}

impl Session {
    fn new() -> Self {
        Self { editor: Editor::default(), calls: Vec::new(), effects: Vec::new() }
    }

    fn with(text: &str) -> Self {
        let mut session = Self::new();
        session.editor.set_formats(false);
        session.press("C-x C-f");
        session.write("/a.rs");
        session.press("RET");
        session.answer(Ok(Answer::Opened {
            file: FileId(0),
            path: "/a.rs".into(),
            text: text.into(),
        }));
        session.calls.clear();
        session
    }

    fn take(&mut self, effects: Vec<Effect>) {
        for effect in effects {
            match effect {
                Effect::Send(request) => self.calls.push(request),
                other => self.effects.push(other),
            }
        }
    }

    fn press(&mut self, keys: &str) {
        for key in keys.split(' ') {
            let effects = self.editor.press(key.parse().unwrap());
            self.take(effects);
        }
    }

    fn write(&mut self, text: &str) {
        for character in text.chars() {
            let effects = self.editor.press(Key::character(character));
            self.take(effects);
        }
    }

    fn answer(&mut self, result: Result<Answer, Problem>) {
        let id = self.calls.last().unwrap().id;
        let effects = self.editor.receive(Reply { id, result });
        self.take(effects);
    }

    fn text(&self) -> String {
        self.editor.document().text().to_string()
    }
}

#[test]
fn a_file_opens_by_its_path() {
    let mut session = Session::new();
    session.press("C-x C-f");
    assert_eq!(session.editor.prompt().unwrap().label, "Open file: ");
    session.write("/a.rs");
    session.press("RET");
    assert_eq!(session.calls.last().unwrap().call, Call::Open { path: "/a.rs".into() });
    session.answer(Ok(Answer::Opened { file: FileId(4), path: "/a.rs".into(), text: "hi".into() }));
    assert_eq!(session.text(), "hi");
    assert_eq!(session.editor.name(), "a.rs");
}

#[test]
fn each_change_goes_to_the_host() {
    let mut session = Session::with("b");
    session.write("a");
    session.press("C-z");
    let mut copy = text_editor_text::Text::from("b");
    let mut edits = 0;
    for request in &session.calls {
        if let Call::Edit { file: FileId(0), change } = &request.call {
            change.apply(&mut copy).unwrap();
            edits += 1;
        }
    }
    assert_eq!(edits, 2);
    assert_eq!(copy.to_string(), "b");
}

#[test]
fn a_save_that_works_clears_the_mark_of_a_change() {
    let mut session = Session::with("");
    session.write("a");
    assert!(session.editor.is_modified());
    session.press("C-x C-s");
    assert_eq!(
        session.calls.last().unwrap().call,
        Call::Save { file: FileId(0), overwrite: false }
    );
    session.answer(Ok(Answer::Done));
    assert!(!session.editor.is_modified());
    assert_eq!(session.editor.message(), "Saved /a.rs");
}

#[test]
fn typing_during_a_save_stays_marked() {
    let mut session = Session::with("");
    session.write("a");
    session.press("C-x C-s");
    let save = session.calls.last().unwrap().id;
    session.write("b");
    session.editor.receive(Reply { id: save, result: Ok(Answer::Done) });
    assert!(session.editor.is_modified());
}

#[test]
fn a_file_that_changed_on_disk_needs_a_yes() {
    let mut session = Session::with("");
    session.write("a");
    session.press("C-x C-s");
    session.answer(Err(Problem::ChangedOnDisk));
    assert!(session.editor.message().contains("changed on disk"));
    session.press("C-x C-s");
    assert!(session.editor.prompt().unwrap().label.contains("changed on disk"));
    session.write("y");
    assert_eq!(session.calls.last().unwrap().call, Call::Save { file: FileId(0), overwrite: true });
}

#[test]
fn a_command_runs_by_its_name() {
    let mut session = Session::with("one");
    session.press("M-x");
    session.write("end-of-f");
    assert_eq!(session.editor.offers()[0].0, "end-of-file");
    session.press("RET");
    session.write("!");
    assert_eq!(session.text(), "one!");
}

#[test]
fn an_unfinished_chord_shows_and_can_be_canceled() {
    let mut session = Session::with("");
    session.press("C-x");
    assert_eq!(session.editor.pending(), "C-x");
    session.press("C-g");
    assert_eq!(session.editor.pending(), "");
    session.write("s");
    assert_eq!(session.text(), "s");
}

#[test]
fn an_unknown_chord_says_so_and_types_nothing() {
    let mut session = Session::with("");
    session.press("C-x q");
    assert_eq!(session.text(), "");
    assert_eq!(session.editor.message(), "C-x q is undefined");
}

#[test]
fn escape_closes_a_prompt() {
    let mut session = Session::with("");
    session.press("M-x ESC");
    assert!(session.editor.prompt().is_none());
}

#[test]
fn cut_and_paste_use_the_system_clipboard() {
    let mut session = Session::with("one two");
    session.press("C-SPC M-f C-w");
    assert_eq!(session.effects, [Effect::Copy("one".into())]);
    session.press("C-e C-y");
    assert_eq!(session.effects.last(), Some(&Effect::Paste));
    let effects = session.editor.paste("one\r\n");
    session.take(effects);
    assert_eq!(session.text(), " twoone\n");
}

#[test]
fn a_run_of_kills_goes_to_the_clipboard_together() {
    let copies = |session: &mut Session| -> Vec<_> {
        let copies = session.effects.drain(..).filter_map(|effect| match effect {
            Effect::Copy(text) => Some(text),
            _ => None,
        });
        copies.collect()
    };
    let mut session = Session::with("one\ntwo\nthree\nfour");
    session.press("C-k C-k C-k");
    assert_eq!(copies(&mut session), ["one", "one\n", "one\ntwo"]);
    let ends: [fn(&mut Session); 6] = [
        |session| session.press("C-f C-b"),
        |session| session.press("x DEL"),
        |session| session.press("C-x q"),
        |session| {
            session.editor.click(0, 0, false);
        },
        |session| {
            session.editor.paste("");
        },
        |session| session.press("C-g"),
    ];
    for end in ends {
        let mut session = Session::with("one\ntwo");
        session.editor.screen(5, 40);
        session.press("C-k");
        end(&mut session);
        session.press("C-k C-k");
        assert_eq!(copies(&mut session), ["one", "\n", "\ntwo"]);
    }
}

#[test]
fn several_cursors_copy_and_paste_piece_by_piece() {
    let last = |session: &Session| match session.effects.last() {
        Some(Effect::Copy(text)) => text.clone(),
        _ => String::new(),
    };
    let paste = |session: &mut Session, text: &str| {
        let effects = session.editor.paste(text);
        session.take(effects);
    };
    let mut session = Session::with("a1\nb22\nc333\n");
    session.editor.screen(5, 40);
    session.press("C-S-down C-k C-k");
    let lines = last(&session);
    assert_eq!((lines.as_str(), session.text().as_str()), ("a1\nb22\n", "c333\n"));
    paste(&mut session, &lines);
    assert_eq!(session.text(), "a1\nb22\nc333\n");
    // As many cursors as pieces get one each, and any other number gets all of them.
    session.press("C-g M-< C-S-down C-SPC C-f M-w");
    let letters = last(&session);
    assert_eq!(letters, "a\nb");
    session.press("C-e");
    paste(&mut session, &letters);
    assert_eq!(session.text(), "a1a\nb22b\nc333\n");
    paste(&mut session, "-");
    assert_eq!(session.text(), "a1a-\nb22b-\nc333\n");
    session.press("C-g M->");
    paste(&mut session, &letters);
    assert_eq!(session.text(), "a1a-\nb22b-\nc333\na\nb");
}

#[test]
fn a_copy_or_a_cut_of_nothing_keeps_the_clipboard() {
    let mut session = Session::with("one\n");
    session.press("M-> M-w C-w C-k");
    assert_eq!(session.effects, []);
}

#[test]
fn what_the_mouse_selects_goes_to_a_middle_click() {
    let mut session = Session::with("one two");
    session.editor.screen(5, 40);
    session.editor.click(0, 4, false);
    assert_eq!(session.editor.release(), []);
    session.editor.click(0, 7, true);
    assert_eq!(session.editor.release(), [Effect::OfferSelection("two".into())]);
    let effects = session.editor.paste_at(Some((0, 0)), "two");
    session.take(effects);
    assert_eq!(session.text(), "twoone two");
}

#[test]
fn a_middle_click_pastes_into_an_open_prompt() {
    let mut session = Session::with("one two");
    session.editor.screen(5, 40);
    session.press("C-e C-x C-f");
    session.editor.paste_at(Some((0, 0)), "/b");
    session.editor.paste_at(None, ".rs");
    session.press("RET");
    assert_eq!(session.calls.last().unwrap().call, Call::Open { path: "/b.rs".into() });
    assert_eq!(session.editor.document().selections().primary().head, 7);
}

#[test]
fn the_mark_lets_a_movement_select() {
    let mut session = Session::with("one two");
    session.press("C-SPC C-f C-f");
    assert_eq!(session.editor.document().selections().primary().range(), 0..2);
    session.press("C-g C-f");
    assert!(session.editor.document().selections().primary().is_empty());
}

#[test]
fn a_cursor_can_be_added_below() {
    let mut session = Session::with("a\nb");
    session.press("C-S-down");
    session.write("-");
    assert_eq!(session.text(), "-a\n-b");
    session.press("ESC");
    assert_eq!(session.editor.document().selections().len(), 1);
}

#[test]
fn quitting_with_a_change_asks_first() {
    let mut session = Session::with("");
    session.press("C-x C-c");
    assert_eq!(session.effects, [Effect::Quit]);
    session.effects.clear();
    session.write("a");
    session.press("C-x C-c");
    assert_eq!(session.effects, []);
    session.write("n");
    assert!(session.effects.is_empty() && session.editor.prompt().is_none());
    session.press("C-x C-c");
    session.write("y");
    assert_eq!(session.effects, [Effect::Quit]);
}

#[test]
fn each_default_key_can_be_read_and_each_command_has_help() {
    for (keys, command) in text_editor_window::DEFAULT_KEYS {
        for key in keys.split(' ') {
            let parsed: Key = key.parse().unwrap();
            assert_eq!(parsed.to_string(), key, "{command:?}");
        }
    }
    for command in Command::ALL {
        assert!(command.help().ends_with('.'), "{command:?}");
    }
}

#[test]
fn shift_with_a_movement_selects_and_a_movement_alone_ends_it() {
    let mut session = Session::with("one two");
    session.press("S-right C-S-right");
    assert_eq!(session.editor.document().selections().primary().range(), 0..3);
    session.press("right");
    assert!(session.editor.document().selections().primary().is_empty());
    session.press("S-DEL");
    assert_eq!(session.text(), "on two");
}

#[test]
fn a_host_that_ends_is_named_in_the_bottom_line() {
    let mut session = Session::with("");
    session.editor.disconnect("The host process exited", Duration::ZERO);
    let message = "The host process exited. The next save starts a new one";
    assert_eq!(session.editor.message(), message);
}
