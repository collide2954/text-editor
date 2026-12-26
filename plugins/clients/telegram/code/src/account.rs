use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap, HashSet};

use text_editor_interface::clock::Clock;

use crate::messages::{self, ChatId, ChatKind, MessageId};
use crate::telegram::{Dialog, Listing, Message, Muted, News, Reaction, Whom};

/// A change that the window receives after an update.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Told {
    Message(ChatId, Message),
    Reactions(ChatId, MessageId, Vec<Reaction>),
    Deleted(ChatId, Vec<MessageId>),
    /// The chat is not in the list, which has to be loaded again.
    Stranger,
}

/// The chats of the user with their unread messages.
#[derive(Debug, Default)]
pub struct Account {
    chats: HashMap<ChatId, Entry>,
    muted: Muted,
    /// The chats that are never in the list, such as channels.
    strangers: HashSet<ChatId>,
}

#[derive(Debug)]
struct Entry {
    dialog: Dialog,
    /// The time of the last message, which stays the same if that message is deleted.
    time: i64,
    /// The position in the list of Telegram, which has the pinned chats in the order of the user.
    place: usize,
    /// The newest messages without a gap, after the window has requested them.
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

    /// Returns the stored copies of a message.
    fn copies(&mut self, id: MessageId) -> impl Iterator<Item = &mut Message> {
        let known = self.tail.as_mut().and_then(|tail| tail.get_mut(&id));
        known.into_iter().chain(self.dialog.last.as_mut().filter(|last| last.id == id))
    }

    /// Returns a stored message.
    fn stored(&self, id: MessageId) -> Option<&Message> {
        let known = self.tail.as_ref().and_then(|tail| tail.get(&id));
        known.or_else(|| self.dialog.last.as_ref().filter(|last| last.id == id))
    }

    /// Replaces an edited message, and returns the new version.
    fn edit(&mut self, mut message: Message) -> Message {
        if let Some(old) = self.copies(message.id).next() {
            keep_own(&mut message.reactions, &old.reactions);
        }
        for old in self.copies(message.id) {
            old.clone_from(&message);
        }
        message
    }

    /// Replaces the reactions to a message, and returns them if the message is stored.
    fn react(&mut self, id: MessageId, mut reactions: Vec<Reaction>) -> Option<Vec<Reaction>> {
        keep_own(&mut reactions, &self.copies(id).next()?.reactions);
        for message in self.copies(id) {
            message.reactions.clone_from(&reactions);
        }
        Some(reactions)
    }

    /// Removes messages, and returns the numbers of those that were stored.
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
    /// Stores the list of Telegram. Returns the chats that are open in the window and lack messages
    /// from the time without a connection.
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
                // The messages of an empty one are requested already.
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

    /// Records that a chat is not in the list of Telegram.
    pub fn ignore(&mut self, chat: ChatId) {
        if !self.chats.contains_key(&chat) {
            self.strangers.insert(chat);
        }
    }

    pub fn has(&self, chat: ChatId) -> bool {
        self.chats.contains_key(&chat)
    }

    /// Starts to store the messages of a chat. This happens before the request for them, so that no
    /// new message is lost during the request.
    pub fn open(&mut self, chat: ChatId) {
        if let Some(entry) = self.chats.get_mut(&chat) {
            entry.tail.get_or_insert_default();
        }
    }

    /// Stores the messages that Telegram returned for a chat.
    pub fn read(&mut self, chat: ChatId, messages: &[Message]) {
        if let Some(tail) = self.chats.get_mut(&chat).and_then(|entry| entry.tail.as_mut()) {
            for message in messages {
                tail.entry(message.id).or_insert_with(|| message.clone());
            }
        }
    }

    /// Returns a stored message.
    pub fn message(&self, chat: ChatId, message: MessageId) -> Option<&Message> {
        self.chats.get(&chat)?.stored(message)
    }

    /// Returns the reactions to a stored message with this one as the only reaction of the user.
    pub fn with_own(
        &self,
        chat: ChatId,
        message: MessageId,
        emoji: Option<&str>,
    ) -> Option<Vec<Reaction>> {
        let mut reactions = self.message(chat, message)?.reactions.clone();
        for old in reactions.iter_mut().filter(|old| old.is_own == Some(true)) {
            (old.count, old.is_own) = (old.count.saturating_sub(1), Some(false));
        }
        if let Some(emoji) = emoji {
            let is_own = Some(true);
            match reactions.iter_mut().find(|old| old.emoji == emoji) {
                Some(old) => (old.count, old.is_own) = (old.count + 1, is_own),
                None => reactions.push(Reaction { emoji: emoji.into(), count: 1, is_own }),
            }
        }
        reactions.retain(|reaction| reaction.count > 0);
        Some(reactions)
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
                vec![Told::Message(chat, entry.edit(message))]
            }
            News::Reactions { chat, message, reactions } => {
                let entry = self.chats.get_mut(&chat);
                let reactions = entry.and_then(|entry| entry.react(message, reactions));
                let told = |reactions| Told::Reactions(chat, message, reactions);
                reactions.map(told).into_iter().collect()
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

    /// Whether a message is after the last read one in a chat with unread messages.
    pub fn is_news(&self, chat: ChatId, up_to: MessageId) -> bool {
        self.chats
            .get(&chat)
            .is_some_and(|entry| entry.dialog.unread > 0 && up_to > entry.dialog.read_up_to)
    }

    /// Marks a chat as read up to a message.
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

    /// Returns the chats in the order of the list. The pinned chats come first, then the others from
    /// the newest to the oldest message, and then the archived ones.
    pub fn chats(&self, clock: &Clock) -> Vec<messages::Chat> {
        let mut entries: Vec<_> = self.chats.values().collect();
        entries.sort_by_key(|entry| {
            let Dialog { is_archived, is_pinned, .. } = entry.dialog;
            let pinned = if is_pinned { entry.place } else { usize::MAX };
            (is_archived, pinned, Reverse(entry.time), entry.place)
        });
        let now = clock.now();
        let chat = |entry: &Entry| {
            let dialog = &entry.dialog;
            messages::Chat {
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

    /// Returns the next second in which the list changes without an update, because a day or the mute
    /// of a chat ends.
    pub fn next_change(&self, clock: &Clock) -> i64 {
        let ends = self.chats.values().map(|entry| self.muted_until(&entry.dialog));
        let now = clock.now();
        ends.filter(|end| *end > now).fold(clock.tomorrow(), i64::min)
    }
}

/// Copies whether the user is among the old reactions to the new ones that do not contain this.
fn keep_own(new: &mut [Reaction], old: &[Reaction]) {
    for reaction in new.iter_mut().filter(|reaction| reaction.is_own.is_none()) {
        let same = old.iter().find(|old| old.emoji == reaction.emoji);
        reaction.is_own = same.and_then(|same| same.is_own);
    }
}

/// Converts reactions to the form for the window.
pub fn listed(reactions: &[Reaction]) -> Vec<messages::Reaction> {
    let listed = |reaction: &Reaction| messages::Reaction {
        emoji: reaction.emoji.clone(),
        count: usize::try_from(reaction.count).unwrap_or(usize::MAX),
        is_own: reaction.is_own == Some(true),
    };
    reactions.iter().map(listed).collect()
}

/// Converts a message to the form for the window.
pub fn worded(message: &Message, clock: &Clock) -> messages::Message {
    messages::Message {
        id: message.id,
        sender: message.sender.clone(),
        is_own: message.is_own,
        time: clock.time(message.time),
        content: message.content.clone(),
        text: message.text.clone(),
        original: message.original.clone(),
        is_edited: message.is_edited,
        reactions: listed(&message.reactions),
    }
}
