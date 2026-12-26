use std::collections::BTreeSet;

use super::Network;
use super::command::COMMANDS;
use crate::chat::ChatKind;

/// The number of completions that are returned.
const MOST: usize = 50;

/// The words that can replace the last word of an input.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Completion {
    /// The byte of the input at which the word starts.
    pub start: usize,
    /// The words with the space after them. The best one is first.
    pub words: Vec<String>,
}

impl Network {
    /// Completes the last word before the cursor. `text` is the input up to it.
    pub(crate) fn complete(&self, chat: u32, text: &str) -> Completion {
        let start = text
            .rfind(char::is_whitespace)
            .map_or(0, |space| space + text[space..].chars().next().map_or(0, char::len_utf8));
        let word = &text[start..];
        let words = match word.strip_prefix('/') {
            Some(command) if start == 0 => {
                let names = COMMANDS.iter().map(|(name, _)| *name);
                names
                    .filter(|name| name.starts_with(command))
                    .map(|name| format!("/{name} "))
                    .collect()
            }
            _ if self.server.is_channel(word) => self.channels_with(word),
            _ => self.nicks_with(chat, word, if start == 0 { ": " } else { " " }),
        };
        Completion { start, words }
    }

    fn channels_with(&self, start: &str) -> Vec<String> {
        let start = self.server.case.fold(start);
        let channels = self.chats.values().filter(|chat| chat.kind == ChatKind::Channel);
        let names = channels.map(|chat| (self.server.case.fold(&chat.name), &chat.name));
        let mut names: Vec<_> = names.filter(|(key, _)| key.starts_with(&start)).collect();
        names.sort();
        names.into_iter().take(MOST).map(|(_, name)| format!("{name} ")).collect()
    }

    /// Returns nicks. Those who spoke last are first.
    fn nicks_with(&self, number: u32, start: &str, end: &str) -> Vec<String> {
        let Some(chat) = self.chat(number) else { return Vec::new() };
        let case = self.server.case;
        let start = case.fold(start);
        let speakers = chat.history.messages().rev().filter(|message| !message.is_own);
        let speakers = speakers.map(|message| message.sender.as_str());
        let is_there = |nick: &&str| {
            chat.kind != ChatKind::Channel || chat.members.contains_key(&case.fold(nick))
        };
        let person = (chat.kind == ChatKind::Person).then_some(chat.name.as_str());
        let all = chat.members.values().map(|member| member.nick.as_str());
        let mut known = BTreeSet::from([case.fold(&self.nick)]);
        let nicks = speakers.filter(is_there).chain(person).chain(all);
        nicks
            .filter(|nick| !nick.is_empty())
            .filter(|nick| {
                let key = case.fold(nick);
                key.starts_with(&start) && known.insert(key)
            })
            .take(MOST)
            .map(|nick| format!("{nick}{end}"))
            .collect()
    }
}
