use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap, HashSet};

use text_editor_telegram_protocol::{self as protocol, ChatId, ChatKind, MessageId};

use crate::clock::Clock;
use crate::telegram::{Dialog, Listing, Message, Muted, News, Whom};

/// What the window has to know after some news.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Told {
    Message(ChatId, Message),
    Deleted(ChatId, Vec<MessageId>),
    /// The chat is not in the list, so a new list is due.
    Stranger,
}

/// The chats of the user and what is new in them.
#[derive(Debug, Default)]
pub struct Account {
    chats: HashMap<ChatId, Entry>,
    muted: Muted,
    /// The chats that no list has, such as channels.
    strangers: HashSet<ChatId>,
}

#[derive(Debug)]
struct Entry {
    dialog: Dialog,
    /// The time of the last message. It stays when that message is deleted.
    time: i64,
    /// The place in the list of Telegram, which has the pinned chats in the order of the user.
    place: usize,
    /// The newest messages without a gap, once the window has asked for them.
    tail: Option<BTreeMap<MessageId, Message>>,
}

impl Entry {
    fn new(place: usize, dialog: Dialog) -> Self {
        let time = dialog.last.as_ref().map_or(0, |last| last.time);
        Self { dialog, time, place, tail: None }
    }

    fn is_unread(&self, message: &Message) -> bool {
        !message.is_own && message.id > self.dialog.read_up_to
    }

    fn newest(&self) -> Option<MessageId> {
        let last = self.dialog.last.as_ref().map(|last| last.id);
        let tail = self.tail.as_ref().and_then(|tail| tail.keys().next_back().copied());
        last.max(tail)
    }

    fn add(&mut self, message: Message) {
        if self.newest().is_none_or(|newest| message.id > newest) {
            self.dialog.unread += u32::from(self.is_unread(&message));
            self.time = message.time;
            self.dialog.last = Some(message.clone());
        }
        if let Some(tail) = &mut self.tail {
            tail.insert(message.id, message);
        }
    }

    fn edit(&mut self, message: &Message) {
        let known = self.tail.as_mut().and_then(|tail| tail.get_mut(&message.id));
        for old in known.into_iter().chain(&mut self.dialog.last) {
            if old.id == message.id {
                old.clone_from(message);
            }
        }
    }

    /// Removes the messages that are known here, and returns their numbers.
    fn delete(&mut self, messages: &[MessageId]) -> Vec<MessageId> {
        let mut gone = Vec::new();
        for id in messages {
            let last = self.dialog.last.take_if(|last| last.id == *id);
            let known = self.tail.as_mut().and_then(|tail| tail.remove(id));
            let Some(message) = known.or(last) else { continue };
            self.dialog.unread =
                self.dialog.unread.saturating_sub(u32::from(self.is_unread(&message)));
            gone.push(*id);
        }
        if self.dialog.last.is_none() {
            let tail = self.tail.as_ref();
            self.dialog.last = tail.and_then(|tail| tail.values().next_back().cloned());
        }
        gone
    }

    fn see(&mut self, up_to: MessageId) {
        self.dialog.read_up_to = self.dialog.read_up_to.max(up_to);
        let later = self.tail.iter().flat_map(|tail| tail.values());
        let unread = later.filter(|message| self.is_unread(message)).count();
        self.dialog.unread = self.dialog.unread.min(u32::try_from(unread).unwrap_or(u32::MAX));
    }
}

impl Account {
    /// Takes the list of Telegram. It returns the chats that the window has read and that lack a
    /// message now, because there was no connection for a time.
    pub fn load(&mut self, listing: Listing) -> Vec<ChatId> {
        self.muted = listing.muted;
        let mut old = std::mem::take(&mut self.chats);
        let mut outdated = Vec::new();
        for (place, dialog) in listing.dialogs.into_iter().enumerate() {
            let id = dialog.id;
            let mut entry = Entry::new(place, dialog);
            let tail = old.remove(&id).and_then(|old| old.tail);
            let last = entry.dialog.last.as_ref().map(|last| last.id);
            if let Some(tail) = tail {
                // The messages of an empty one are on their way.
                if tail.is_empty() || last.is_none_or(|last| tail.contains_key(&last)) {
                    entry.tail = Some(tail);
                } else {
                    outdated.push(id);
                }
            }
            self.chats.insert(id, entry);
        }
        outdated
    }

    /// Notes that a chat is not in the list of Telegram either.
    pub fn ignore(&mut self, chat: ChatId) {
        if !self.chats.contains_key(&chat) {
            self.strangers.insert(chat);
        }
    }

    pub fn has(&self, chat: ChatId) -> bool {
        self.chats.contains_key(&chat)
    }

    /// Keeps the messages of a chat from now on. This comes before the question for them, so that
    /// none is lost on the way.
    pub fn open(&mut self, chat: ChatId) {
        if let Some(entry) = self.chats.get_mut(&chat) {
            entry.tail.get_or_insert_default();
        }
    }

    /// Takes the messages that Telegram had for a chat.
    pub fn read(&mut self, chat: ChatId, messages: &[Message]) {
        if let Some(tail) = self.chats.get_mut(&chat).and_then(|entry| entry.tail.as_mut()) {
            for message in messages {
                tail.entry(message.id).or_insert_with(|| message.clone());
            }
        }
    }

    pub fn hear(&mut self, news: News) -> Vec<Told> {
        match news {
            News::Message { chat, message } => match self.chats.get_mut(&chat) {
                Some(entry) => {
                    entry.add(message.clone());
                    vec![Told::Message(chat, message)]
                }
                None if self.strangers.contains(&chat) => Vec::new(),
                None => vec![Told::Stranger],
            },
            News::Edited { chat, message } => {
                let Some(entry) = self.chats.get_mut(&chat) else { return Vec::new() };
                entry.edit(&message);
                vec![Told::Message(chat, message)]
            }
            News::Deleted { chat, messages } => {
                let concerned = self.chats.iter_mut().filter(|(id, entry)| match chat {
                    Some(chat) => **id == chat,
                    None => !entry.dialog.has_own_numbers,
                });
                let gone = concerned.map(|(id, entry)| (*id, entry.delete(&messages)));
                let gone = gone.filter(|(_, messages)| !messages.is_empty());
                gone.map(|(id, messages)| Told::Deleted(id, messages)).collect()
            }
            News::Read { chat, up_to, unread } => {
                if let Some(entry) = self.chats.get_mut(&chat)
                    && up_to >= entry.dialog.read_up_to
                {
                    entry.dialog.read_up_to = up_to;
                    entry.dialog.unread = unread;
                }
                Vec::new()
            }
            News::Muted { whom, until } => {
                match whom {
                    Whom::People => self.muted.people = until.unwrap_or(0),
                    Whom::Groups => self.muted.groups = until.unwrap_or(0),
                    Whom::Chat(chat) => {
                        if let Some(entry) = self.chats.get_mut(&chat) {
                            entry.dialog.muted_until = until;
                        }
                    }
                }
                Vec::new()
            }
        }
    }

    /// Whether Telegram has to know that the user has seen a chat up to a message.
    pub fn is_news(&self, chat: ChatId, up_to: MessageId) -> bool {
        self.chats
            .get(&chat)
            .is_some_and(|entry| entry.dialog.unread > 0 && up_to > entry.dialog.read_up_to)
    }

    /// Notes that the user has seen a chat up to a message, once Telegram knows it.
    pub fn see(&mut self, chat: ChatId, up_to: MessageId) {
        if let Some(entry) = self.chats.get_mut(&chat) {
            entry.see(up_to);
        }
    }

    fn muted_until(&self, dialog: &Dialog) -> i64 {
        dialog.muted_until.unwrap_or(match dialog.kind {
            ChatKind::Person => self.muted.people,
            ChatKind::Group => self.muted.groups,
        })
    }

    /// The chats in the order for the user: the pinned ones, then those with the last message
    /// first, and then the archive.
    pub fn chats(&self, clock: &Clock) -> Vec<protocol::Chat> {
        let mut entries: Vec<_> = self.chats.values().collect();
        entries.sort_by_key(|entry| {
            let Dialog { is_archived, is_pinned, .. } = entry.dialog;
            let pinned = if is_pinned { entry.place } else { usize::MAX };
            (is_archived, pinned, Reverse(entry.time), entry.place)
        });
        let now = clock.now();
        let chat = |entry: &Entry| {
            let dialog = &entry.dialog;
            protocol::Chat {
                id: dialog.id,
                name: dialog.name.clone(),
                kind: dialog.kind,
                unread: dialog.unread,
                is_muted: self.muted_until(dialog) > now,
                when: if entry.time == 0 { String::new() } else { clock.when(entry.time) },
                last: dialog.last.as_ref().map(|last| worded(last, clock)),
            }
        };
        entries.into_iter().map(chat).collect()
    }

    /// The second in which the list changes by itself, because a day or the silence of a chat ends.
    pub fn next_change(&self, clock: &Clock) -> i64 {
        let ends = self.chats.values().map(|entry| self.muted_until(&entry.dialog));
        let now = clock.now();
        ends.filter(|end| *end > now).fold(clock.tomorrow(), i64::min)
    }
}

/// A message as the window gets it.
pub fn worded(message: &Message, clock: &Clock) -> protocol::Message {
    protocol::Message {
        id: message.id,
        sender: message.sender.clone(),
        is_own: message.is_own,
        time: clock.time(message.time),
        content: message.content.clone(),
        text: message.text.clone(),
    }
}
