//! A window with a journal in a folder. It is not a part of `session`, because the tests of plugins use that
//! module without `tempfile`.
#![allow(dead_code, reason = "each test program uses a part of it")]

use std::sync::mpsc::{Receiver, channel};
use std::thread;
use std::time::Duration;

use tempfile::TempDir;
use text_editor_protocol::{Answer, Call, FileId, Problem, Reply};
use text_editor_window::{Effect, Journal, JournalNews, News};

use crate::session::Session;

pub const ID: FileId = FileId(7);

pub struct Window {
    pub session: Session,
    pub journal: Journal,
    news: Receiver<JournalNews>,
}

impl Window {
    /// Starts a window, and hears first what earlier ones have left.
    pub fn new(data: &TempDir) -> Self {
        let (sender, news) = channel();
        let journal = Journal::start(data.path(), move |news| drop(sender.send(news)));
        let mut window = Self { session: Session::new(), journal, news };
        window.hear();
        window
    }

    pub fn with(data: &TempDir, path: &str, text: &str) -> Self {
        let mut window = Self::new(data);
        window.open(ID, path, text);
        window
    }

    pub fn hear(&mut self) {
        let news = self.news.recv_timeout(Duration::from_secs(20)).unwrap();
        let effects = self.session.editor.hear_journal(news);
        self.session.take(effects);
        self.follow();
    }

    /// Opens a file with its text on the disk. The journal sorts the files by their last changes, and
    /// the clock for them on Windows has steps of up to 16 ms, so this waits for the next step.
    pub fn open(&mut self, file: FileId, path: &str, text: &str) {
        let effects = self.session.editor.open(path);
        self.session.take(effects);
        // After this, the journal has finished the earlier changes.
        self.answer_open(file, path, text);
        thread::sleep(Duration::from_millis(20));
    }

    /// Answers the last request to open a file.
    pub fn answer_open(&mut self, file: FileId, path: &str, text: &str) {
        self.follow();
        let id = self.session.last(|call| matches!(call, Call::Open { path: own } if own == path));
        let result = Ok(Answer::Opened { file, path: path.into(), text: text.into() });
        self.reply(id, result);
    }

    /// Sends the new jobs to the journal, as the window does after each event.
    pub fn follow(&mut self) {
        let mut effects = self.session.editor.journal();
        effects.append(&mut self.session.effects);
        for effect in effects {
            match effect {
                Effect::Journal(job) => self.journal.send(job),
                other => self.session.effects.push(other),
            }
        }
    }

    pub fn reply(&mut self, id: u64, result: Result<Answer, Problem>) {
        let reply = Reply { id, result };
        if let Some(news) = self.journal.reader().before(&News::Reply(reply.clone())) {
            self.session.editor.hear_journal(news);
        }
        let effects = self.session.editor.receive(reply);
        self.session.take(effects);
        self.follow();
    }

    pub fn press(&mut self, keys: &str) {
        for key in keys.split(' ') {
            self.session.press(key);
            self.follow();
        }
    }

    pub fn write(&mut self, text: &str) {
        for character in text.chars() {
            self.session.write(&character.to_string());
            self.follow();
        }
    }

    pub fn save(&mut self) {
        self.session.editor.set_formats(false);
        self.press("C-x C-s");
        let id = self.session.last(|call| matches!(call, Call::Save { .. }));
        self.session.reply(id, Ok(Answer::Done));
        self.follow();
    }

    pub fn quit(mut self) {
        self.press("C-x C-c");
        if self.message().ends_with("Quit anyway? (y/n) ") {
            self.press("y");
        }
        assert!(self.session.effects.contains(&Effect::Quit));
    }

    pub fn text(&self) -> String {
        self.session.text()
    }

    pub fn message(&mut self) -> String {
        self.session.editor.set_size(20, 200);
        self.session.editor.screen(20, 200).bottom
    }

    pub fn edits(&self) -> usize {
        self.session
            .calls
            .iter()
            .filter(|request| matches!(request.call, Call::Edit { .. }))
            .count()
    }
}

pub fn data() -> TempDir {
    tempfile::tempdir().unwrap()
}
