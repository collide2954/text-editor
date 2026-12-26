//! An editor with the keys of this plugin.

use std::path::Path;

use text_editor_plugin::Package;
use text_editor_protocol::{Answer, FileId, Reply, Request};
use text_editor_window::{Editor, Effect, Key, KeyTable};

/// Reads the key table from the source of the plugin.
pub fn table() -> KeyTable {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let read = |name: &str| (name.to_owned(), std::fs::read(folder.join(name)).unwrap());
    let files = ["plugin.toml", "keys.toml", "LICENSE"].map(read).into();
    let (_, bytes) = text_editor_plugin::pack(&files).unwrap();
    KeyTable::read(&Package::read(&bytes).unwrap()).unwrap().remove(0)
}

/// The texts of the comparison with Vim.
pub const TEXTS: &[&str] = &[
    "fn main() {\n    let one = foo(bar, \"a b\");\n    if one { two(); }\n\n    // Say it. Say more.  End\n}\n",
    "one two  three\n\n\nfour, five; six(seven[8]) nine\n    ten\neleven twelve\n",
    "a\n",
    "{ a { b } (c, d) }\nx.y->z == (1 + 2) * 3;\n\nlast line 'with' `quotes` \"and\\\" more\"\nend\n",
    "First sentence. Second one!  Third?\nStill third\n\nNew part. End\n<a href=\"x\"><b>bold</b> text</a>\n",
];

pub struct Session {
    pub editor: Editor,
    pub calls: Vec<Request>,
    pub effects: Vec<Effect>,
    pub clipboard: String,
}

impl Session {
    /// Opens a file with a text and with the cursor at its start.
    pub fn new(text: &str, table: &KeyTable) -> Self {
        let mut session = Self {
            editor: Editor::default(),
            calls: Vec::new(),
            effects: Vec::new(),
            clipboard: String::new(),
        };
        session.editor.set_key_table(Some(table.clone()));
        let effects = session.editor.open("/a.txt");
        session.take(effects);
        session.answer(Answer::Opened {
            file: FileId(0),
            path: "/a.txt".into(),
            text: text.into(),
        });
        session
    }

    /// Fills the clipboard and makes an insertion that `.` can repeat, as in the script for Vim.
    pub fn prepare(&mut self, line: usize, column: usize) {
        self.clipboard = "Reg".into();
        self.press(&format!("iQ<ESC>u{line}G{column}|"));
    }

    pub fn take(&mut self, effects: Vec<Effect>) {
        for effect in effects {
            match effect {
                Effect::Send(request) => self.calls.push(request),
                Effect::Copy(text) => self.clipboard = text,
                Effect::Paste => {
                    let text = self.clipboard.clone();
                    let effects = self.editor.paste(&text);
                    self.take(effects);
                }
                other => self.effects.push(other),
            }
        }
    }

    pub fn key(&mut self, key: Key) {
        let effects = self.editor.press(key);
        self.take(effects);
    }

    /// Presses the keys of a string. `<` starts the name of a key, such as `<ESC>` or `<C-d>`, and
    /// `<<` is the character itself.
    pub fn press(&mut self, keys: &str) {
        let mut rest = keys;
        while let Some(character) = rest.chars().next() {
            let (name, length) = match rest.strip_prefix('<') {
                Some(own) if own.starts_with('<') => ("<", 2),
                Some(own) => {
                    let name = own.split('>').next().unwrap();
                    (name, name.len() + 2)
                }
                None if character == ' ' => ("SPC", 1),
                None => (&rest[..character.len_utf8()], character.len_utf8()),
            };
            self.key(name.parse().unwrap());
            rest = &rest[length..];
        }
    }

    pub fn text(&self) -> String {
        self.editor.document().text().to_string()
    }

    /// Returns the line and the column of the cursor, counted from 1.
    pub fn place(&self) -> (usize, usize) {
        let place =
            self.editor.document().text().place(self.editor.document().selections().cursor());
        (place.line + 1, place.column + 1)
    }

    /// Returns the text of the mode in the mode line.
    pub fn mode(&mut self) -> String {
        self.editor.screen(24, 80).mode.editing.unwrap_or_default()
    }

    /// Returns the text of the minibuffer.
    pub fn bottom(&mut self) -> String {
        self.editor.screen(24, 80).bottom
    }

    pub fn answer(&mut self, answer: Answer) {
        let id = self.calls.last().unwrap().id;
        let effects = self.editor.receive(Reply { id, result: Ok(answer) });
        self.take(effects);
    }
}
