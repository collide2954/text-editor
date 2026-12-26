use std::cell::OnceCell;
use std::collections::VecDeque;
use std::mem;
use std::sync::Arc;

use serde_json::Value;

use super::message::Message;
use super::output::{Fault, Form, Output, Shown, name, shown};
use super::paper::{Paper, clean};

/// The number of outputs that are kept from the start and from the end of a run.
const FIRST: usize = 60;
const LAST: usize = 40;
/// Maximum number of bytes of one output, and of the outputs at the start and at the end of a run.
pub const LARGEST: usize = 64 * 1024 * 1024;

/// Collects the outputs of one run of a cell. If they are too many or too large, it keeps the first and
/// the last ones, because all kernels share the memory of the plugin.
#[derive(Clone, Debug, Default)]
pub struct Outputs {
    first: Vec<Kept>,
    /// Is empty until `first` is full.
    last: VecDeque<Kept>,
    /// The number of outputs between `first` and `last` that were left out.
    left_out: usize,
    /// Whether the next output replaces all others.
    is_replaced: bool,
}

#[derive(Clone, Debug)]
enum Kept {
    Text {
        paper: Paper,
        is_error: bool,
        /// The text of the paper, after the first use.
        text: OnceCell<Arc<str>>,
    },
    Fault(Fault),
    Shown {
        shown: Shown,
        name: Option<String>,
        weight: usize,
    },
}

impl Kept {
    fn new(shown: Shown, name: Option<String>) -> Self {
        let size = shown.weight();
        let form = if size > LARGEST { Form::TooLarge(size) } else { shown.form };
        let shown = Shown { text: shown.text, form };
        Self::Shown { weight: shown.weight(), shown, name }
    }

    /// Returns about how many bytes the output needs.
    fn weight(&self) -> usize {
        match self {
            Self::Text { paper, .. } => paper.weight(),
            Self::Fault(Fault { name, value, trace }) => name.len() + value.len() + trace.len(),
            Self::Shown { weight, .. } => *weight,
        }
    }

    fn output(&self) -> Output {
        match self {
            Self::Text { paper, is_error, text } => Output::Text {
                text: Arc::clone(text.get_or_init(|| paper.text().into())),
                is_error: *is_error,
                lost: paper.lost(),
            },
            Self::Fault(fault) => Output::Fault(fault.clone()),
            Self::Shown { shown, .. } => Output::Shown(shown.clone()),
        }
    }
}

impl Outputs {
    /// Adds a message of the run, and returns whether the outputs have changed.
    pub fn hear(&mut self, message: &Message) -> bool {
        self.add(&message.kind, &message.content)
    }

    pub fn add(&mut self, kind: &str, content: &Value) -> bool {
        let word = |name: &str| content[name].as_str().unwrap_or_default();
        match kind {
            "stream" => {
                let (text, is_error) = (word("text"), word("name") == "stderr");
                if text.is_empty() {
                    return false;
                }
                self.print(text, is_error);
            }
            "error" => {
                let lines = content["traceback"].as_array().into_iter().flatten();
                let lines: Vec<&str> = lines.filter_map(Value::as_str).collect();
                let (name, value) = (word("ename").to_owned(), clean(word("evalue")));
                let trace = clean(&lines.join("\n")).into();
                self.push(Kept::Fault(Fault { name, value, trace }));
            }
            "display_data" | "execute_result" => {
                self.push(Kept::new(shown(content), name(content)));
            }
            "update_display_data" => return self.update(content),
            "clear_output" if content["wait"] == true => {
                self.is_replaced = true;
                return false;
            }
            "clear_output" => return !mem::take(self).first.is_empty(),
            _ => return false,
        }
        true
    }

    pub fn list(&self) -> Vec<Output> {
        let left_out = (self.left_out > 0).then_some(Output::LeftOut(self.left_out));
        let first = self.first.iter().map(Kept::output);
        first.chain(left_out).chain(self.last.iter().map(Kept::output)).collect()
    }

    /// Adds the error of a run, unless a message has already reported one. Returns whether the
    /// outputs have changed.
    pub fn fail(&mut self, fault: Fault) -> bool {
        let is_new =
            !self.first.iter().chain(&self.last).any(|kept| matches!(kept, Kept::Fault(_)));
        if is_new {
            self.push(Kept::Fault(fault));
        }
        is_new
    }

    fn push(&mut self, kept: Kept) {
        self.replace();
        self.last.push_back(kept);
        self.settle();
    }

    fn replace(&mut self) {
        if self.is_replaced {
            *self = Self::default();
        }
    }

    fn print(&mut self, new: &str, is_error: bool) {
        self.replace();
        if let Some(Kept::Text { paper, is_error: known, text }) =
            self.last.back_mut().or_else(|| self.first.last_mut())
            && *known == is_error
        {
            paper.write(new);
            text.take();
            self.settle();
        } else {
            let mut paper = Paper::default();
            paper.write(new);
            self.push(Kept::Text { paper, is_error, text: OnceCell::new() });
        }
    }

    /// Replaces each displayed value with the same display ID.
    fn update(&mut self, content: &Value) -> bool {
        let Some(changed) = name(content) else { return false };
        let new = Kept::new(shown(content), Some(changed.clone()));
        let mut is_changed = false;
        for kept in self.first.iter_mut().chain(&mut self.last) {
            if let Kept::Shown { name: Some(name), .. } = kept
                && *name == changed
            {
                kept.clone_from(&new);
                is_changed = true;
            }
        }
        self.settle();
        is_changed
    }

    /// Fills the start of the run, and drops the outputs that do not fit.
    fn settle(&mut self) {
        let weight = |kept: &mut dyn Iterator<Item = &Kept>| kept.map(Kept::weight).sum::<usize>();
        // An output can grow after it has found a place.
        while weight(&mut self.first.iter()) > LARGEST
            && let Some(kept) = self.first.pop()
        {
            if self.left_out == 0 {
                self.last.push_front(kept);
            } else {
                self.left_out += 1;
            }
        }
        while self.left_out == 0
            && self.first.len() < FIRST
            && let Some(next) = self.last.front()
            && weight(&mut self.first.iter()) + next.weight() <= LARGEST
        {
            self.first.extend(self.last.pop_front());
        }
        while self.last.len() > LAST || weight(&mut self.last.iter()) > LARGEST {
            self.last.pop_front();
            self.left_out += 1;
        }
    }
}
