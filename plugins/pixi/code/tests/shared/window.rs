//! A window and a host for the tests of the plugin.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::time::Duration;

use text_editor_interface::{
    Answer, Call, Choice, Form, FromPlugin, Outcome, Problem, Program, Project, QuestionId,
    ServiceEvent, Stream, ToPlugin, View, ViewId,
};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::time::timeout;
use wasm_plugin_pixi::{System, run};

/// A window that keeps the views of the plugin.
pub struct Window {
    plugin: UnboundedSender<ToPlugin>,
    heard: UnboundedReceiver<FromPlugin>,
    pub views: BTreeMap<ViewId, View>,
    pub shown: Option<ViewId>,
    /// The line and the cell where the plugin has put the cursor.
    pub cursor: (u32, u16),
    question: Cell<QuestionId>,
}

impl Window {
    pub fn tell(&self, message: ToPlugin) {
        self.plugin.send(message).unwrap();
    }

    /// Runs a command for a file or folder.
    pub fn command(&self, command: &str, path: &str, environment: Option<&str>) {
        let project = Project {
            folder: "/".into(),
            path: path.into(),
            environment: environment.map(str::to_owned),
        };
        self.tell(ToPlugin::RunIn { command: command.into(), project });
    }

    /// Returns the next message that is not about a view. The test fails after a day without one.
    pub async fn next(&mut self) -> FromPlugin {
        loop {
            match timeout(Duration::from_hours(24), self.heard.recv()).await.unwrap().unwrap() {
                FromPlugin::Open(view) => drop(self.views.insert(view.id, view)),
                FromPlugin::Change { view, first, end, lines } => {
                    let view = self.views.get_mut(&view).unwrap();
                    view.lines.splice(first as usize..end as usize, lines);
                }
                FromPlugin::Status { view, status, .. } => {
                    self.views.get_mut(&view).unwrap().status = status;
                }
                FromPlugin::Show { view } => self.shown = Some(view),
                FromPlugin::Go { line, cell, .. } => self.cursor = (line, cell),
                message => return message,
            }
        }
    }

    /// Waits until the plugin has nothing more to do.
    pub async fn settle(&mut self) {
        let silent = timeout(Duration::from_secs(60), self.next()).await;
        assert!(silent.is_err(), "{silent:?}");
    }

    /// Returns the label and the form of the next question.
    pub async fn question(&mut self) -> (String, Form) {
        match self.next().await {
            FromPlugin::Ask { question, label, form } => {
                self.question.set(question);
                (label, form)
            }
            message => panic!("{message:?}"),
        }
    }

    /// Returns the rows of the next question with choices, each with its columns.
    pub async fn choices(&mut self, label: &str) -> Vec<String> {
        let (own, form) = self.question().await;
        assert_eq!(own, label);
        match form {
            Form::Choice { choices } => rows(&choices),
            form => panic!("{form:?}"),
        }
    }

    pub fn answer(&self, answer: Option<Answer>) {
        self.tell(ToPlugin::Answered { question: self.question.get(), answer });
    }

    pub fn choose(&self, name: &str) {
        self.answer(Some(Answer::Text(name.into())));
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

    /// Returns the next command in the terminal.
    pub async fn ran(&mut self) -> Program {
        match self.next().await {
            FromPlugin::Call { call: Call::RunInTerminal(program), .. } => program,
            message => panic!("{message:?}"),
        }
    }

    /// Returns the texts of the visible view, with a bar between the columns.
    pub fn lines(&self) -> Vec<String> {
        let view = &self.views[&self.shown.unwrap()];
        let line = |line: &text_editor_interface::Line| {
            line.pieces.iter().map(|piece| piece.text.as_str()).collect::<Vec<_>>().join(" | ")
        };
        view.lines.iter().map(line).collect()
    }
}

fn rows(choices: &[Choice]) -> Vec<String> {
    let row = |choice: &Choice| {
        let columns = [&choice.name, &choice.detail, &choice.help];
        let columns: Vec<_> = columns.into_iter().filter(|text| !text.is_empty()).collect();
        columns.into_iter().map(String::as_str).collect::<Vec<_>>().join(" | ")
    };
    choices.iter().map(row).collect()
}

/// Answers the calls of the plugin with the files and the `pixi` of a system.
async fn host(
    system: &impl System,
    stored: &RefCell<BTreeMap<String, Vec<u8>>>,
    mut messages: UnboundedReceiver<FromPlugin>,
    plugin: UnboundedSender<ToPlugin>,
    window: UnboundedSender<FromPlugin>,
) {
    while let Some(message) = messages.recv().await {
        let FromPlugin::Call { request, call } = message else {
            let _ = window.send(message);
            continue;
        };
        let missing = || Problem::Failed("The file does not exist".into());
        let result = match call {
            Call::ReadFile { path } => {
                let text = system.read(&path).await.ok_or_else(missing);
                text.map(|text| Outcome::Content(text.into()))
            }
            Call::ListFolder { path } => Ok(Outcome::Names(system.names(&path).await)),
            Call::Start { program: Program { name, arguments, folder }, variables } => {
                assert_eq!(name, "pixi");
                let call = wasm_plugin_pixi::Call { arguments, folder, variables };
                system.run(&call).await.map_err(Problem::Failed).map(|output| {
                    let parts = [(Stream::Output, output.output), (Stream::Errors, output.errors)];
                    for (stream, text) in parts {
                        let event = ServiceEvent::Printed { request, stream, text: text.into() };
                        let _ = plugin.send(ToPlugin::Service(event));
                    }
                    Outcome::Exited { code: Some(i32::from(!output.is_success)) }
                })
            }
            Call::Stop { .. } => continue,
            Call::Load { name } => Ok(Outcome::Loaded(stored.borrow().get(&name).cloned())),
            Call::Save { name, content } => {
                stored.borrow_mut().insert(name, content);
                Ok(Outcome::Done)
            }
            Call::RunInTerminal(_) => {
                let _ = window.send(FromPlugin::Call { request, call });
                Ok(Outcome::Done)
            }
            call => panic!("{call:?}"),
        };
        let _ = plugin.send(ToPlugin::Replied { request, result });
    }
}

/// Runs the plugin with a window until the end of a test.
pub async fn with(system: &impl System, test: impl AsyncFnOnce(&mut Window)) {
    with_files(system, &RefCell::default(), test).await;
}

/// Runs the plugin with the files that it has stored before.
pub async fn with_files(
    system: &impl System,
    stored: &RefCell<BTreeMap<String, Vec<u8>>>,
    test: impl AsyncFnOnce(&mut Window),
) {
    let (plugin, messages) = unbounded_channel();
    let (editor, calls) = unbounded_channel();
    let (other, heard) = unbounded_channel();
    let question = Cell::new(QuestionId(0));
    let mut window = Window {
        plugin: plugin.clone(),
        heard,
        views: BTreeMap::new(),
        shown: None,
        cursor: (0, 0),
        question,
    };
    tokio::select! {
        () = run(messages, editor) => panic!("the plugin has ended"),
        () = host(system, stored, calls, plugin, other) => panic!("the host has ended"),
        () = test(&mut window) => {}
    }
}
