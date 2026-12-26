//! A question in the minibuffer with options. One letter runs one of them, and `TAB` lists all.

use super::git_view::GitQuestion;
use super::prompts::{Prompt, Purpose};
use super::{Editor, Effect};
use crate::command::Command;
use crate::key::Key;
use crate::question::list;

/// The maximum number of keys that wait for the options.
const MOST_EARLY: usize = 32;

/// One of the answers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pick {
    pub letter: char,
    /// The words in the question, such as `origin/main`.
    pub name: String,
    pub help: String,
    /// Whether the option does something now. If not, only the list of all options shows it, and its
    /// help is the reason.
    pub applies: bool,
    pub act: GitQuestion,
}

/// The answers to a question.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Options {
    /// The host has not sent yet what the answers depend on. The keys of the user wait.
    Waiting {
        /// The ID of the request.
        call: u64,
        early: Vec<Key>,
    },
    Offered(Vec<Pick>),
}

impl Options {
    pub fn offers(&self) -> &[Pick] {
        match self {
            Self::Waiting { .. } => &[],
            Self::Offered(offers) => offers,
        }
    }
}

impl Editor {
    /// Opens a question whose options follow with the answer to a request.
    pub(super) fn ask_options_later(&mut self, label: String, call: u64) {
        let options = Options::Waiting { call, early: Vec::new() };
        self.ask(label, Purpose::Options(options));
    }

    /// Closes the question that waits for an answer, and returns the keys that the user has pressed
    /// since then. This is `None` if the user has canceled the question.
    pub(super) fn take_early_keys(&mut self, call: u64) -> Option<Vec<Key>> {
        let is_own = |prompt: &mut Prompt| {
            let Purpose::Options(Options::Waiting { call: own, .. }) = &prompt.purpose else {
                return false;
            };
            *own == call
        };
        match self.prompt.take_if(is_own)?.purpose {
            Purpose::Options(Options::Waiting { early, .. }) => Some(early),
            _ => None,
        }
    }

    /// Passes the keys that have waited to the prompt that they were for.
    pub(super) fn press_early_keys(&mut self, keys: Vec<Key>) -> Vec<Effect> {
        let mut effects = Vec::new();
        for key in keys {
            if self.prompt.is_some() {
                effects.extend(self.press_in_prompt(key));
            }
        }
        effects
    }

    /// Creates a question such as `Fetch from origin (u) or all remotes (a)? `.
    pub(super) fn with_options(start: &str, offers: Vec<Pick>) -> Prompt {
        let named = offers.iter().filter(|offer| offer.applies);
        let words = named.map(|offer| format!("{} ({})", offer.name, offer.letter));
        let label = format!("{start} {}? ", list(&words.collect::<Vec<_>>(), "or"));
        Prompt::new(label, String::new(), Purpose::Options(Options::Offered(offers)))
    }

    /// Handles a key as the answer to a question with options.
    pub(super) fn answer_option(&mut self, prompt: Prompt, key: Key) -> Vec<Effect> {
        let mut prompt = prompt;
        let Purpose::Options(options) = &mut prompt.purpose else { return Vec::new() };
        if let Options::Waiting { early, .. } = options {
            if early.len() < MOST_EARLY {
                early.push(key);
            }
            self.prompt = Some(prompt);
            return Vec::new();
        }
        let own = options.offers().iter().find(|own| key.typed() == Some(own.letter));
        if let Some(act) = own.map(|own| own.act.clone()) {
            return self.agree_in_git(act);
        }
        let has_pane = prompt.has_pane();
        let command = self.keys.get([key].as_slice()).copied();
        let lists = matches!(
            command,
            Some(Command::Indent | Command::Outdent | Command::Down | Command::Up)
        );
        self.prompt = Some(if lists { prompt.with_pane() } else { prompt });
        match command {
            Some(Command::NewLine) if has_pane => self.finish_prompt(),
            Some(command @ (Command::Down | Command::Up)) if has_pane => self.run_in_line(command),
            _ => Vec::new(),
        }
    }
}
