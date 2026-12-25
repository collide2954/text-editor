//! The chats of Telegram in the whole program, with made-up people.

use text_editor_telegram_protocol::{
    Answer, Chat, ChatId, ChatKind, Content, Event, FromTelegram, Message, MessageId, Reply, State,
    Time, VERSION,
};
use text_editor_window::{Editor, Effect, Screen, TelegramJob};

use crate::page::tests::assert_picture;

fn message(id: i32, sender: &str, clock: &str, content: Content, text: &str) -> Message {
    let day = if id < 3 { "Thursday, 24 December 2026" } else { "Friday, 25 December 2026" };
    let time = Time { day: day.into(), clock: clock.into() };
    let is_own = sender.is_empty();
    Message { id: MessageId(id), sender: sender.into(), is_own, time, content, text: text.into() }
}

fn messages() -> Vec<Message> {
    let text = Content::Text;
    let file = Content::File { name: "layout.pdf".into() };
    let voice = Content::Voice { seconds: 67 };
    let long = "The rows look right now. But on the small screen the last column is cut, \
                so I would leave out the size of the files there.";
    vec![
        message(1, "Mira Holt", "21:47", text.clone(), "I tried the new build on both machines."),
        message(2, "", "21:52", text.clone(), "Thank you. Did the pictures load?"),
        message(3, "Mira Holt", "09:12", text.clone(), long),
        message(4, "Mira Holt", "09:13", file, ""),
        message(5, "Jonas Weber", "09:20", voice, ""),
        message(6, "", "09:31", text.clone(), "I agree with Mira. I will change it today."),
        message(7, "Jonas Weber", "09:33", text.clone(), "Can I test it this evening?"),
        message(8, "Mira Holt", "09:34", text, "Me too, please."),
    ]
}

fn chats() -> Vec<Chat> {
    let chat = |id, name: &str, kind, unread, when: &str, last: Message| {
        let (name, when) = (name.to_owned(), when.to_owned());
        Chat { id: ChatId(id), name, kind, unread, is_muted: false, when, last: Some(last) }
    };
    let says = |sender: &str, content, text: &str| message(8, sender, "", content, text);
    let (group, person, text) = (ChatKind::Group, ChatKind::Person, Content::Text);
    let mut news = chat(3, "Climbing on Tuesdays", group, 148, "09:02", {
        says("Lena", text.clone(), "Who has the long rope?")
    });
    news.is_muted = true;
    vec![
        chat(1, "Layout", group, 2, "09:34", says("Mira Holt", text.clone(), "Me too, please.")),
        chat(2, "Jonas Weber", person, 1, "09:21", {
            says("Jonas Weber", Content::Voice { seconds: 12 }, "")
        }),
        news,
        chat(4, "Aunt Ruth", person, 0, "24 Dec", says("", text, "See you on Saturday!")),
        chat(5, "Tom\u{e1}s Rivera", person, 0, "3 Dec", {
            says("Tom\u{e1}s Rivera", Content::Picture, "The view from the office")
        }),
    ]
}

/// An editor that shows the chats, without a program for Telegram.
struct Session {
    editor: Editor,
    last: u64,
}

impl Session {
    fn new() -> Self {
        let mut session = Self { editor: Editor::default(), last: 0 };
        session.take(Vec::new());
        session.press("M-x t e l e g r a m RET");
        session.answer(Answer::Hello { version: VERSION });
        session.tell(FromTelegram::Event(Event::State(State::Online)));
        session.tell(FromTelegram::Event(Event::Chats(chats())));
        session
    }

    fn take(&mut self, effects: Vec<Effect>) {
        for effect in effects {
            if let Effect::Telegram(TelegramJob::Send(request)) = effect {
                self.last = request.id;
            }
        }
    }

    fn press(&mut self, keys: &str) {
        for key in keys.split(' ') {
            let effects = self.editor.press(key.parse().unwrap());
            self.take(effects);
        }
    }

    fn tell(&mut self, message: FromTelegram) {
        let effects = self.editor.hear_telegram(message);
        self.take(effects);
    }

    fn answer(&mut self, answer: Answer) {
        self.tell(FromTelegram::Reply(Reply { id: self.last, result: Ok(answer) }));
    }

    fn screen(&mut self) -> Screen {
        self.editor.screen(18, 82)
    }
}

const SIZE: (f32, f32) = (720.0, 408.0);

#[test]
fn the_chats_look_as_they_did() {
    let mut session = Session::new();
    let effects = session.editor.set_size(18, 82);
    session.take(effects);
    assert_picture("chats", &session.screen(), SIZE, None);
    session.press("RET");
    session.answer(Answer::Messages { messages: messages(), is_start: true });
    session.press("Y e s , SPC f r o m SPC s i x .");
    assert_picture("chat", &session.screen(), SIZE, None);
}

/// The program without a window, from `M-x telegram` to a script and back.
#[cfg(unix)]
mod program {
    use std::fs::{self, File};
    use std::path::Path;
    use std::process::Command;
    use std::sync::mpsc::channel;
    use std::thread;
    use std::time::Duration;

    use iced::futures::{StreamExt, executor::block_on};
    use iced_test::runtime::{Action, task::into_stream};
    use text_editor_protocol::{read, write};
    use text_editor_telegram_protocol::{Call, Request};

    use super::*;
    use crate::options::Options;
    use crate::page::Input;
    use crate::{App, Message};

    /// Writes a program that says all this, and then keeps what it hears in a file.
    fn script(folder: &Path, says: &[FromTelegram]) {
        let mut words = File::create(folder.join("words")).unwrap();
        for message in says {
            write(&mut words, message).unwrap();
        }
        let text = format!("#!/bin/sh\ncd '{}'\ncat words\nexec cat > calls\n", folder.display());
        fs::write(folder.join("text"), text).unwrap();
        // A copy by another program is not open here, so it can start at once.
        let mut install = Command::new("install");
        install.args(["-m", "755", "text", "telegram"]).current_dir(folder);
        assert!(install.status().unwrap().success());
    }

    #[test]
    fn the_program_starts_and_shows_its_chats() {
        let folder = tempfile::tempdir().unwrap();
        let hello = Reply { id: 1, result: Ok(Answer::Hello { version: VERSION }) };
        script(
            folder.path(),
            &[
                FromTelegram::Reply(hello),
                FromTelegram::Event(Event::State(State::Online)),
                FromTelegram::Event(Event::Chats(chats())),
            ],
        );
        let options = Options {
            host: Some(folder.path().join("no-host")),
            telegram: Some(folder.path().join("telegram")),
            ..Options::default()
        };
        let (mut app, task) = App::new(&options, &folder.path().join("data"));
        let (sender, messages) = channel();
        thread::spawn(move || {
            let mut actions = into_stream(task).unwrap();
            while let Some(action) = block_on(actions.next()) {
                if let Action::Output(message) = action
                    && sender.send(message).is_err()
                {
                    break;
                }
            }
        });
        let _ = app.update(Message::Input(Input::Size { rows: 18, cells: 82, width: 82 }));
        for key in "M-x t e l e g r a m RET".split(' ') {
            let _ = app.update(Message::Input(Input::Key(key.parse().unwrap())));
        }
        while app.screen.mode.chats != 2 {
            let message = messages.recv_timeout(Duration::from_secs(20));
            let _ = app.update(message.expect("the chats did not come"));
        }
        assert_eq!(app.title(), "*chats* - Text Editor");
        assert_eq!(app.screen.rows.len(), 5);

        // The end of its input ends the program, and then all calls are in the file.
        app.telegram = None;
        while app.screen.mode.language != "Telegram, offline" {
            let message = messages.recv_timeout(Duration::from_secs(20));
            let _ = app.update(message.expect("the program did not end"));
        }
        let mut calls = File::open(folder.path().join("calls")).unwrap();
        let first = read::<Request>(&mut calls).unwrap().unwrap();
        assert_eq!(first, Request { id: 1, call: Call::Hello { version: VERSION } });
    }
}
