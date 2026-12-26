//! An editor with files in the memory for the tests of the plugin.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::time::Duration;

use text_editor_interface::{
    Answer, Call, Choice, Document, DocumentEvent, DocumentId, DocumentPlace, Form, FromPlugin,
    Outcome, Problem, Project, QuestionId, TextEdit, ToPlugin, View, ViewId, edited,
};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::time::timeout;
use wasm_plugin_endnote::{Files, run};

use super::Memory;

/// A window that keeps the views of the plugin and the open files.
pub struct Window<'a> {
    files: &'a Memory,
    plugin: UnboundedSender<ToPlugin>,
    heard: UnboundedReceiver<FromPlugin>,
    pub views: BTreeMap<ViewId, View>,
    pub shown: Option<ViewId>,
    pub cursor: u32,
    /// The path, the text and the number of changes of each open file.
    pub documents: BTreeMap<DocumentId, (String, String, u32)>,
    question: Cell<QuestionId>,
}

impl Window<'_> {
    pub fn tell(&self, message: ToPlugin) {
        self.plugin.send(message).unwrap();
    }

    /// Runs a command at the cursor of the visible view.
    pub fn command(&self, command: &str) {
        let place = self.shown.map(|view| text_editor_interface::Place {
            view,
            line: self.cursor,
            item: self.views[&view].lines[self.cursor as usize].item,
            input: None,
            cursor: None,
        });
        self.tell(ToPlugin::Run { command: command.into(), place });
    }

    /// Opens a file as the user does.
    pub fn open(&mut self, path: &str, text: &str) -> DocumentId {
        let id = DocumentId(self.documents.len() as u64 + 1);
        self.documents.insert(id, (path.into(), text.into(), 0));
        let document = Document { id, path: path.into(), text: text.into(), is_saved: true };
        self.tell(ToPlugin::Document(DocumentEvent::Opened(document)));
        id
    }

    /// Runs `endnote-cite` at the bar in a text, which replaces the text of the document.
    pub fn cite(&mut self, document: DocumentId, text: &str) {
        let at = text.find('|').unwrap();
        let position = u32::try_from(text[..at].chars().count()).unwrap();
        let old = u32::try_from(self.documents[&document].1.chars().count()).unwrap();
        let edit = TextEdit { start: 0, end: old, text: text.replacen('|', "", 1) };
        self.edit(document, edit);
        let project = Project { folder: "/p".into(), path: "/p/a.qmd".into(), environment: None };
        self.tell(ToPlugin::RunAt {
            command: "endnote-cite".into(),
            place: DocumentPlace { document, position },
            project: Some(project),
        });
    }

    pub fn edit(&mut self, document: DocumentId, edit: TextEdit) {
        let (_, text, changes) = self.documents.get_mut(&document).unwrap();
        *text = edited(text, std::slice::from_ref(&edit));
        *changes += 1;
        self.tell(ToPlugin::Document(DocumentEvent::Changed { document, edits: vec![edit] }));
    }

    pub fn text(&self, path: &str) -> &str {
        let document = self.documents.values().find(|(own, _, _)| own == path);
        document.map_or("not open", |(_, text, _)| text)
    }

    /// Returns the next message that is not about a view or a document. The test fails after a day
    /// without one.
    pub async fn next(&mut self) -> FromPlugin {
        loop {
            match timeout(Duration::from_hours(24), self.heard.recv()).await.unwrap().unwrap() {
                FromPlugin::Open(view) | FromPlugin::OpenBelow(view) => {
                    self.views.insert(view.id, view);
                }
                FromPlugin::Change { view, first, end, lines } => {
                    let view = self.views.get_mut(&view).unwrap();
                    view.lines.splice(first as usize..end as usize, lines);
                }
                FromPlugin::Status { view, status, .. } => {
                    self.views.get_mut(&view).unwrap().status = status;
                }
                FromPlugin::Show { view } => self.shown = Some(view),
                FromPlugin::Peek { view } => assert!(self.views.contains_key(&view)),
                FromPlugin::Close { view } => drop(self.views.remove(&view)),
                FromPlugin::Go { line, .. } => self.cursor = line,
                FromPlugin::Replace { document, changes, start, end, text } => {
                    assert_eq!(self.documents[&document].2, changes);
                    self.edit(document, TextEdit { start, end, text });
                }
                FromPlugin::Call { request, call: Call::OpenDocument { path } } => {
                    let text = self.files.files.borrow().get(&path).cloned().unwrap_or_default();
                    let result = if path.starts_with("/p/") {
                        let id = self.open(&path, &String::from_utf8(text).unwrap());
                        Ok(Outcome::Document(id))
                    } else {
                        Err(Problem::Failed("The file is not in the project".into()))
                    };
                    self.tell(ToPlugin::Replied { request, result });
                }
                message => return message,
            }
        }
    }

    /// Waits until the plugin has nothing more to do.
    pub async fn settle(&mut self) {
        let silent = timeout(Duration::from_secs(60), self.next()).await;
        assert!(silent.is_err(), "{silent:?}");
    }

    pub async fn question(&mut self) -> (String, Form) {
        match self.next().await {
            FromPlugin::Ask { question, label, form } => {
                self.question.set(question);
                (label, form)
            }
            message => panic!("{message:?}"),
        }
    }

    pub fn answer(&self, answer: Option<Answer>) {
        self.tell(ToPlugin::Answered { question: self.question.get(), answer });
    }

    pub fn choose(&self, name: &str) {
        self.answer(Some(Answer::Text(name.into())));
    }

    /// Selects a folder in the prompt for the library.
    pub async fn select(&mut self, folder: &str) {
        let expected = ("Folder with the EndNote library: ".into(), Form::Folder);
        assert_eq!(self.question().await, expected);
        self.answer(Some(Answer::Folder(folder.into())));
    }

    /// Types a text in the prompt of a search, and returns the rows and the problem.
    pub async fn search(&mut self, text: &str) -> (Vec<String>, String) {
        self.tell(ToPlugin::Typed { question: self.question.get(), text: text.into() });
        match self.next().await {
            FromPlugin::Found { text: own, choices, problem, .. } if own == text => {
                (rows(&choices), problem)
            }
            message => panic!("{message:?}"),
        }
    }

    pub async fn said(&mut self) -> String {
        match self.next().await {
            FromPlugin::Say(text) => text,
            message => panic!("{message:?}"),
        }
    }

    /// Returns the texts of a view, with a bar between the columns.
    pub fn lines(&self, view: u32) -> Vec<String> {
        let line = |line: &text_editor_interface::Line| {
            line.pieces.iter().map(|piece| piece.text.as_str()).collect::<Vec<_>>().join(" | ")
        };
        self.views[&ViewId(view)].lines.iter().map(line).collect()
    }

    /// Returns the texts of the lines with a reference.
    pub fn references(&self, view: u32) -> Vec<String> {
        let lines = self.lines(view).into_iter().zip(&self.views[&ViewId(view)].lines);
        lines.filter(|(_, line)| line.item.is_some()).map(|(text, _)| text).collect()
    }

    /// Moves the cursor to the first line that contains a text.
    pub fn go_to(&mut self, text: &str) {
        let lines = self.lines(self.shown.unwrap().0);
        let line = lines.iter().position(|line| line.contains(text)).unwrap();
        self.cursor = u32::try_from(line).unwrap();
    }
}

fn rows(choices: &[Choice]) -> Vec<String> {
    let row = |choice: &Choice| {
        let columns = [&*choice.name, &choice.detail, &choice.help];
        columns.into_iter().filter(|text| !text.is_empty()).collect::<Vec<_>>().join(" | ")
    };
    choices.iter().map(row).collect()
}

/// The files that the plugin has stored.
pub type Stored = RefCell<BTreeMap<String, Vec<u8>>>;

/// Answers the calls of the plugin about files.
async fn host(
    files: &Memory,
    stored: &Stored,
    mut messages: UnboundedReceiver<FromPlugin>,
    plugin: UnboundedSender<ToPlugin>,
    window: UnboundedSender<FromPlugin>,
) {
    while let Some(message) = messages.recv().await {
        let (request, call) = match message {
            FromPlugin::Call { request, call } if !matches!(call, Call::OpenDocument { .. }) => {
                (request, call)
            }
            message => {
                let _ = window.send(message);
                continue;
            }
        };
        let result = match call {
            Call::ReadPart { path, start, length } => {
                files.part(&path, start, length).await.map(Outcome::Content)
            }
            Call::ReadFile { path } => files.part(&path, 0, u32::MAX).await.map(Outcome::Content),
            Call::ListFolder { path } => files.names(&path).await.map(Outcome::Names),
            Call::Load { name } => Ok(Outcome::Loaded(stored.borrow().get(&name).cloned())),
            Call::Save { name, content } => {
                stored.borrow_mut().insert(name, content);
                Ok(Outcome::Done)
            }
            call => panic!("{call:?}"),
        };
        let result = result.map_err(Problem::Failed);
        let _ = plugin.send(ToPlugin::Replied { request, result });
    }
}

/// Runs the plugin with a window until the end of a test.
pub async fn with(files: &Memory, stored: &Stored, test: impl AsyncFnOnce(&mut Window<'_>)) {
    let (plugin, messages) = unbounded_channel();
    let (editor, calls) = unbounded_channel();
    let (other, heard) = unbounded_channel();
    let mut window = Window {
        files,
        plugin: plugin.clone(),
        heard,
        views: BTreeMap::new(),
        shown: None,
        cursor: 0,
        documents: BTreeMap::new(),
        question: Cell::new(QuestionId(0)),
    };
    window.tell(ToPlugin::Attached { zone: "UTC".into(), width: 110 });
    tokio::select! {
        () = run(messages, editor) => panic!("the plugin has ended"),
        () = host(files, stored, calls, plugin, other) => panic!("the host has ended"),
        () = test(&mut window) => {}
    }
}
