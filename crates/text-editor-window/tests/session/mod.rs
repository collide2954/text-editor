#![allow(dead_code, reason = "each test program uses a part of it")]

pub mod listing;

use text_editor_plugin::Manifest;
use text_editor_protocol::{Answer, Call, FileId, PluginVersion, Problem, Reply, Request};
use text_editor_window::{Code, Contents, Editor, Effect, Key, PluginNews, Row};

/// An editor with a list of its calls in place of a host.
pub struct Session {
    pub editor: Editor,
    pub calls: Vec<Request>,
    pub effects: Vec<Effect>,
    /// The commands of `M-x` that the editor remembers.
    pub remembered: Vec<String>,
}

impl Session {
    pub fn new() -> Self {
        Self {
            editor: Editor::default(),
            calls: Vec::new(),
            effects: Vec::new(),
            remembered: Vec::new(),
        }
    }

    pub fn with(text: &str) -> Self {
        let mut session = Self::new();
        session.open(FileId(0), "/a.rs", text);
        session
    }

    /// An editor with a file and an active plugin that has code.
    pub fn with_plugin(manifest: &str) -> Self {
        let Manifest { id, name, code, commands, .. } = Manifest::read(manifest).unwrap();
        let version =
            PluginVersion { id: id.clone(), version: "1.0.0".into(), sha256: [0; 32], file: None };
        let code = Code { id, name, rights: code.unwrap().rights, commands };
        let contents = Contents { code: vec![code], ..Contents::default() };
        let (plugins, message) = (vec![version], String::new());
        let mut session = Self::with("text");
        let effects =
            session.editor.hear_plugins(PluginNews::Active { plugins, contents, message });
        session.take(effects);
        session
    }

    pub fn open(&mut self, file: FileId, path: &str, text: &str) {
        self.calls.clear();
        let effects = self.editor.open(&format!("somewhere{path}"));
        self.take(effects);
        self.answer(Ok(Answer::Opened { file, path: path.into(), text: text.into() }));
        self.calls.remove(0);
    }

    pub fn take(&mut self, effects: Vec<Effect>) {
        for effect in effects {
            match effect {
                Effect::Send(request) => self.calls.push(request),
                Effect::Remember(command) => self.remembered.push(command),
                other => self.effects.push(other),
            }
        }
    }

    pub fn press(&mut self, keys: &str) {
        for key in keys.split(' ') {
            let effects = self.editor.press(key.parse().unwrap());
            self.take(effects);
        }
    }

    /// Clicks at a row and a cell of the pane below the file.
    pub fn take_click(&mut self, row: usize, cell: usize) {
        let effects = self.editor.click_pane(Some((row, cell)));
        self.take(effects);
    }

    pub fn write(&mut self, text: &str) {
        for character in text.chars() {
            let effects = self.editor.press(Key::character(character));
            self.take(effects);
        }
    }

    /// The number of the last call of a kind.
    pub fn last(&self, is_wanted: impl Fn(&Call) -> bool) -> u64 {
        self.calls.iter().rfind(|request| is_wanted(&request.call)).unwrap().id
    }

    pub fn reply(&mut self, id: u64, result: Result<Answer, Problem>) {
        let effects = self.editor.receive(Reply { id, result });
        self.take(effects);
    }

    pub fn answer(&mut self, result: Result<Answer, Problem>) {
        self.reply(self.calls.last().unwrap().id, result);
    }

    pub fn text(&self) -> String {
        self.editor.document().text().to_string()
    }
}

/// A row as one text, with its parts in their cells.
pub fn line(row: &Row) -> String {
    let parts = row.parts.iter().map(|part| (part.cell, &part.text));
    let mut parts: Vec<_> =
        row.pieces.iter().map(|piece| (piece.cell, &piece.text)).chain(parts).collect();
    parts.sort();
    let mut line = String::new();
    for (cell, text) in parts {
        assert!(line.chars().count() <= cell, "{row:?}");
        line = format!("{line:cell$}{text}");
    }
    line
}
