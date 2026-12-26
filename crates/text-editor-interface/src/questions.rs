//! The questions of a plugin to the user.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;

use tokio::select;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

use crate::{Answer, Choice, Form, FromPlugin, QuestionId, ToPlugin};

/// The questions that wait for their answer. The IDs count from 1, so a plugin uses either this or
/// its own IDs.
#[derive(Debug)]
pub struct Questions {
    messages: UnboundedSender<FromPlugin>,
    next: Cell<u32>,
    waiting: RefCell<HashMap<QuestionId, UnboundedSender<ToPlugin>>>,
}

/// An open question. It disappears if it is dropped without an answer.
struct Open<'a> {
    questions: &'a Questions,
    id: QuestionId,
    heard: UnboundedReceiver<ToPlugin>,
}

impl Questions {
    /// Creates the questions with the queue of the messages to the editor.
    pub fn new(messages: UnboundedSender<FromPlugin>) -> Self {
        Self { messages, next: Cell::new(1), waiting: RefCell::default() }
    }

    /// Asks the user. Returns `None` if the user cancels the question. If the caller drops the future,
    /// the question disappears.
    pub async fn ask(&self, label: String, form: Form) -> Option<Answer> {
        let mut open = self.open(label, form);
        loop {
            if let ToPlugin::Answered { answer, .. } = open.heard.recv().await? {
                return answer;
            }
        }
    }

    /// Asks with the choices that `find` returns for the text of the user. A new text drops the future
    /// for the one before it. Returns the name of the choice.
    pub async fn search<F: Future<Output = Result<Vec<Choice>, String>>>(
        &self,
        label: String,
        find: impl Fn(String) -> F,
    ) -> Option<String> {
        let mut open = self.open(label, Form::Search);
        let mut typed: Option<String> = None;
        loop {
            let found = async {
                match &typed {
                    Some(text) => find(text.clone()).await,
                    None => std::future::pending().await,
                }
            };
            let message = select! {
                biased;
                message = open.heard.recv() => message?,
                found = found => {
                    let text = typed.take().unwrap_or_default();
                    let (choices, problem) = match found {
                        Ok(choices) => (choices, String::new()),
                        Err(problem) => (Vec::new(), problem),
                    };
                    let question = open.id;
                    let _ = self.messages.send(FromPlugin::Found { question, text, choices, problem });
                    continue;
                }
            };
            match message {
                ToPlugin::Typed { text, .. } => typed = Some(text),
                ToPlugin::Answered { answer: Some(Answer::Text(name)), .. } => return Some(name),
                _ => return None,
            }
        }
    }

    fn open(&self, label: String, form: Form) -> Open<'_> {
        let id = QuestionId(self.next.get());
        self.next.set(id.0.wrapping_add(1));
        let (sender, heard) = unbounded_channel();
        self.waiting.borrow_mut().insert(id, sender);
        let _ = self.messages.send(FromPlugin::Ask { question: id, label, form });
        Open { questions: self, id, heard }
    }

    /// Handles a message about a question, and returns every other message.
    pub fn receive(&self, message: ToPlugin) -> Option<ToPlugin> {
        let question = match &message {
            ToPlugin::Typed { question, .. } => *question,
            ToPlugin::Answered { question, .. } => {
                // The editor has closed the question.
                let waiting = self.waiting.borrow_mut().remove(question);
                let _ = waiting.map(|waiting| waiting.send(message));
                return None;
            }
            _ => return Some(message),
        };
        if let Some(waiting) = self.waiting.borrow().get(&question) {
            let _ = waiting.send(message);
        }
        None
    }
}

impl Drop for Open<'_> {
    fn drop(&mut self) {
        if self.questions.waiting.borrow_mut().remove(&self.id).is_some() {
            let _ = self.questions.messages.send(FromPlugin::Withdraw { question: self.id });
        }
    }
}
