//! Recorded keys, which run again as if they were typed.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use super::Editor;
use super::modal::Asked;
use crate::key::Key;

/// The largest number of keys that run without a new one from the user. A macro can run itself.
const MOST_KEYS: usize = 100_000;

/// The longest time that a macro runs, because the window shows nothing and takes no key until then.
const LONGEST: Duration = Duration::from_secs(5);

#[derive(Debug, Default)]
pub(super) struct Macros {
    kept: HashMap<char, Vec<Key>>,
    /// The name and the keys of the current recording.
    recording: Option<(char, Vec<Key>)>,
    last: Option<char>,
    /// The number of the keys at the start of the queue that belong to a macro.
    waiting: usize,
    /// The number of the keys of macros that ran since the last typed one, and the number of bytes
    /// that were inserted since then.
    ran: usize,
    pub added: usize,
    /// The time of the first key of a macro since then.
    start: Option<Instant>,
    /// What the user was asked when the macro started.
    asked: Asked,
}

impl Macros {
    /// Forgets the keys that ran, after the last one.
    pub const fn start_again(&mut self) {
        (self.ran, self.added, self.start) = (0, 0, None);
    }

    pub const fn is_recording(&self) -> bool {
        self.recording.is_some()
    }

    pub const fn is_running(&self) -> bool {
        self.ran > 0
    }

    /// Returns the text of the minibuffer during a recording.
    pub fn text(&self) -> Option<String> {
        self.recording.as_ref().map(|(name, _)| format!("Recording the macro {name}"))
    }
}

impl Editor {
    /// Records the next keys under a name. An uppercase letter adds them to the macro with the
    /// lowercase one.
    pub(super) fn record(&mut self, name: char) {
        let keys = self.macros.kept.get(&name.to_ascii_lowercase()).cloned();
        let keys = keys.filter(|_| name.is_uppercase()).unwrap_or_default();
        self.macros.recording = Some((name.to_ascii_lowercase(), keys));
    }

    /// Ends the recording without its last keys, which are the ones that end it.
    pub(super) fn stop_recording(&mut self, last: usize) {
        if let Some((name, mut keys)) = self.macros.recording.take() {
            keys.truncate(keys.len().saturating_sub(last));
            self.message = format!("Recorded the macro {name}");
            self.macros.kept.insert(name, keys);
        }
    }

    /// Runs a macro before the other waiting keys, or the last one again. Returns whether the macro
    /// exists.
    pub(super) fn play(&mut self, name: Option<char>, times: usize) -> bool {
        let Some(name) = name.or(self.macros.last) else { return false };
        let Some(keys) = self.macros.kept.get(&name.to_ascii_lowercase()) else {
            self.message = format!("No macro has the name {name}");
            return false;
        };
        for _ in 0..times.min(MOST_KEYS / keys.len().max(1)) {
            keys.iter().rev().for_each(|key| self.queue.push_front(*key));
            self.macros.waiting += keys.len();
        }
        self.macros.last = Some(name);
        if self.macros.start.is_none() {
            (self.macros.start, self.macros.asked) = (Some(Instant::now()), self.asked());
        }
        true
    }

    /// Returns the next key that waits. A recording has only the typed ones.
    pub(super) fn next_key(&mut self) -> Option<Key> {
        self.check_macro();
        let key = self.queue.pop_front()?;
        if self.macros.waiting > 0 {
            self.macros.waiting -= 1;
            self.macros.ran += 1;
        } else {
            self.macros.start_again();
            if let Some((_, keys)) = &mut self.macros.recording {
                keys.push(key);
            }
        }
        Some(key)
    }

    /// Ends a macro after a key without an effect, such as a movement that is not possible. As with
    /// the steps of a key, only the user confirms a prompt, answers a question or types into the
    /// terminal. A search only moves the cursor, so it can be a part of a macro.
    fn check_macro(&mut self) {
        if self.macros.waiting == 0 {
            return;
        }
        let is_late = self.macros.start.is_some_and(|start| start.elapsed() > LONGEST);
        if self.macros.ran >= MOST_KEYS || is_late {
            self.end_macro(&format!("The macro ended after {} keys", self.macros.ran));
        } else if self.modes.has_failed || self.asked() != self.macros.asked && !self.is_searching()
        {
            self.end_macro(&self.message.clone());
        }
    }

    pub(super) fn end_macro(&mut self, reason: &str) {
        reason.clone_into(&mut self.message);
        self.queue.drain(..self.macros.waiting);
        self.macros.waiting = 0;
    }

    /// Drops all keys that wait.
    pub(super) fn drop_keys(&mut self) {
        self.queue.clear();
        self.macros.waiting = 0;
    }
}
