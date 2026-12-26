//! The messages of one channel or conversation, in the order of their times.

use std::collections::{BTreeMap, BTreeSet};

/// The number of messages that stay in memory for each conversation.
const LIMIT: usize = 2_000;
/// The number of messages after the user has loaded older ones.
const LARGEST: usize = 10_000;

/// The difference between two times of the same message in milliseconds. A bouncer can send
/// a message again with another time.
const TOLERANCE: i64 = 5_000;
/// The same for a message of the user, which has the time of this computer at first.
const OWN_TOLERANCE: i64 = 120_000;

/// The position of a message in its conversation. It is the time in microseconds, or the next free
/// position after it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MessageId(pub i64);

impl MessageId {
    /// Returns the first position of a time in milliseconds.
    const fn at(time: i64) -> Self {
        Self(time.saturating_mul(1000))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kind {
    #[default]
    Text,
    /// An action of the sender, from `/me`.
    Action,
    /// A message of a program or a server.
    Notice,
    /// Something that happened, such as a new topic. The text describes it, and there is no sender.
    Event,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Message {
    pub id: MessageId,
    /// The time in milliseconds since 1970.
    pub time: i64,
    pub sender: String,
    pub kind: Kind,
    pub text: String,
    pub is_own: bool,
    /// Whether the message contains the nick of the user, or is an invitation.
    pub is_mention: bool,
    pub is_unread: bool,
    /// The ID that the server gave to the message.
    pub(crate) key: Option<String>,
}

impl Message {
    pub(crate) fn event(time: i64, text: String) -> Self {
        Self { time, kind: Kind::Event, text, ..Self::default() }
    }

    fn is_same(&self, other: &Self) -> bool {
        if let (Some(own), Some(other)) = (&self.key, &other.key) {
            return own == other;
        }
        let tolerance = if self.is_own { OWN_TOLERANCE } else { TOLERANCE };
        (self.is_own, self.kind) == (other.is_own, other.kind)
            // The user can have another nick by now.
            && (self.is_own || self.sender == other.sender)
            && self.text == other.text
            && (self.time - other.time).abs() <= tolerance
    }
}

/// A person who came, left or got another nick.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Move {
    Joined(String),
    Left { nick: String, reason: String },
    Renamed { from: String, to: String },
}

/// The effect of [`History::pass`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Passed {
    /// A row is new or has changed.
    Changed(MessageId),
    /// The changes of a row cancel each other, and it does not exist anymore.
    Removed(MessageId),
}

#[derive(Clone, Debug)]
pub struct History {
    messages: BTreeMap<MessageId, Message>,
    limit: usize,
    is_start: bool,
    read_up_to: Option<i64>,
    /// The people who came and left since the last message, in one row.
    passage: Option<(MessageId, Passage)>,
}

impl Default for History {
    fn default() -> Self {
        Self {
            messages: BTreeMap::new(),
            limit: LIMIT,
            is_start: false,
            read_up_to: None,
            passage: None,
        }
    }
}

impl History {
    pub fn messages(&self) -> impl DoubleEndedIterator<Item = &Message> {
        self.messages.values()
    }

    pub fn get(&self, id: MessageId) -> Option<&Message> {
        self.messages.get(&id)
    }

    pub fn is_empty(&self) -> bool {
        self.messages.is_empty()
    }

    /// Whether the first message is the first one of the server too.
    pub const fn is_start(&self) -> bool {
        self.is_start
    }

    pub(crate) const fn set_start(&mut self) {
        self.is_start = true;
    }

    pub fn unread(&self) -> usize {
        self.messages().filter(|message| message.is_unread).count()
    }

    pub fn first_unread(&self) -> Option<MessageId> {
        self.messages().find(|message| message.is_unread).map(|message| message.id)
    }

    pub fn mentions(&self) -> usize {
        self.messages().filter(|message| message.is_unread && message.is_mention).count()
    }

    /// Returns the time up to which the user has read, if it is known.
    pub const fn read_up_to(&self) -> Option<i64> {
        self.read_up_to
    }

    /// Returns the last message of a person, for the list of the conversations.
    pub fn last(&self) -> Option<&Message> {
        self.said().next_back()
    }

    fn said(&self) -> impl DoubleEndedIterator<Item = &Message> {
        self.messages().filter(|message| message.kind != Kind::Event)
    }

    pub(crate) fn newest(&self) -> Option<i64> {
        self.said().map(|message| message.time).max()
    }

    pub(crate) fn oldest(&self) -> Option<i64> {
        self.said().next().map(|message| message.time)
    }

    /// Whether older messages still fit into the memory for this conversation.
    pub(crate) fn has_room(&self) -> bool {
        self.messages.len() < LARGEST
    }

    /// Adds a message that was just sent. It is always the last one, also if the clock of the
    /// server is wrong. Returns `None` if the message is known.
    pub(crate) fn add(&mut self, mut message: Message) -> Option<MessageId> {
        let is_known =
            |key: &String| self.messages().rev().any(|own| own.key.as_ref() == Some(key));
        if message.key.as_ref().is_some_and(is_known) {
            return None;
        }
        self.passage = None;
        message.id = self.next(message.time);
        let id = message.id;
        self.messages.insert(id, message);
        self.trim();
        Some(id)
    }

    fn next(&self, time: i64) -> MessageId {
        let last = self.messages.last_key_value().map_or(i64::MIN, |(id, _)| id.0);
        MessageId::at(time).max(MessageId(last.saturating_add(1)))
    }

    fn trim(&mut self) {
        while self.messages.len() > self.limit {
            self.messages.pop_first();
            self.is_start = false;
        }
    }

    /// Adds messages that the server has stored, without those that are known. A message after the
    /// read position is unread. Without a known position, `is_new` decides. Returns the number of
    /// added messages.
    pub(crate) fn insert(&mut self, messages: Vec<Message>, is_new: bool) -> usize {
        // Two equal messages of a batch are two messages, also if one of them is known.
        let mut matched = BTreeSet::new();
        let mut count = 0;
        for mut message in messages {
            let start = MessageId::at(message.time.saturating_sub(OWN_TOLERANCE));
            let end = MessageId::at(message.time.saturating_add(OWN_TOLERANCE));
            let mut near = self.messages.range_mut(start..=end);
            let known = near.find(|(id, own)| !matched.contains(*id) && own.is_same(&message));
            if let Some((id, own)) = known {
                own.key = own.key.take().or(message.key);
                matched.insert(*id);
                continue;
            }
            message.is_unread &= self.read_up_to.map_or(is_new, |time| message.time > time);
            message.id = MessageId::at(message.time);
            while self.messages.contains_key(&message.id) {
                message.id.0 += 1;
            }
            matched.insert(message.id);
            self.messages.insert(message.id, message);
            count += 1;
        }
        self.limit = self.limit.max(self.messages.len());
        if count > 0 {
            self.passage = None;
        }
        count
    }

    /// Removes the messages before a time, because others between them and the later ones are not
    /// known.
    pub(crate) fn remove_before(&mut self, time: i64) {
        self.messages = self.messages.split_off(&MessageId::at(time));
        self.is_start = false;
        self.passage = None;
    }

    /// Reduces the memory after the user has closed the conversation.
    pub(crate) fn shrink(&mut self) {
        self.limit = LIMIT;
        self.trim();
    }

    /// Marks the messages up to this one as read. Returns the time of the read position if a
    /// message was unread.
    pub(crate) fn see(&mut self, up_to: MessageId) -> Option<i64> {
        let mut time = None;
        let mut has_changed = false;
        for (_, message) in self.messages.range_mut(..=up_to) {
            has_changed |= std::mem::take(&mut message.is_unread);
            if message.kind != Kind::Event {
                time = time.max(Some(message.time));
            }
        }
        self.read_up_to = self.read_up_to.max(time);
        time.filter(|_| has_changed)
    }

    /// Marks the messages up to a time as read, which another client of the user can do. Returns
    /// whether a message was unread.
    pub(crate) fn see_time(&mut self, up_to: i64) -> bool {
        self.read_up_to = self.read_up_to.max(Some(up_to));
        let mut has_changed = false;
        for message in self.messages.values_mut().filter(|message| message.time <= up_to) {
            has_changed |= std::mem::take(&mut message.is_unread);
        }
        has_changed
    }

    /// Records that a person came or left. All such changes between two messages are in one row.
    pub(crate) fn pass(&mut self, time: i64, change: Move) -> Option<Passed> {
        let known = self.passage.take().filter(|(id, _)| self.messages.contains_key(id));
        let is_known = known.is_some();
        let (id, mut passage) = known.unwrap_or_else(|| (self.next(time), Passage::default()));
        passage.add(change);
        let text = passage.text();
        if text.is_empty() {
            self.messages.remove(&id);
            return is_known.then_some(Passed::Removed(id));
        }
        self.messages.insert(id, Message { id, ..Message::event(time, text) });
        self.passage = Some((id, passage));
        self.trim();
        Some(Passed::Changed(id))
    }
}

/// The people who came and left between two messages.
#[derive(Clone, Debug, Default)]
struct Passage {
    people: Vec<Person>,
}

#[derive(Clone, Debug)]
struct Person {
    first_nick: String,
    nick: String,
    was_there: bool,
    is_there: bool,
    reason: String,
}

impl Passage {
    fn add(&mut self, change: Move) {
        let (nick, was_there) = match &change {
            Move::Joined(nick) => (nick, false),
            Move::Left { nick, .. } | Move::Renamed { from: nick, .. } => (nick, true),
        };
        let place = self.people.iter().position(|person| person.nick == *nick);
        let place = place.unwrap_or_else(|| {
            self.people.push(Person {
                first_nick: nick.clone(),
                nick: nick.clone(),
                was_there,
                is_there: was_there,
                reason: String::new(),
            });
            self.people.len() - 1
        });
        let Some(person) = self.people.get_mut(place) else { return };
        match change {
            Move::Joined(_) => person.is_there = true,
            Move::Left { reason, .. } => {
                person.is_there = false;
                person.reason = reason;
            }
            Move::Renamed { to, .. } => person.nick = to,
        }
    }

    fn text(&self) -> String {
        let groups =
            [(false, true, "joined"), (true, false, "left"), (false, false, "joined and left")];
        let mut parts = Vec::new();
        for (was, is, verb) in groups {
            let people = self.people.iter();
            let people = people.filter(|person| (person.was_there, person.is_there) == (was, is));
            let names: Vec<_> = people.map(|person| person.nick.as_str()).collect();
            if !names.is_empty() {
                parts.push(format!("{} {verb}", listed(&names)));
            }
        }
        let others = self.people.iter().filter(|person| person.was_there && person.is_there);
        let renamed = others.filter(|person| person.first_nick != person.nick);
        parts.extend(renamed.map(|person| format!("{} is now {}", person.first_nick, person.nick)));
        let text = parts.join(", ");
        match self.people.as_slice() {
            [one] if !one.is_there && !one.reason.is_empty() => format!("{text}: {}", one.reason),
            _ => text,
        }
    }
}

/// Returns names in a sentence, or their number if there are many.
fn listed(names: &[&str]) -> String {
    match names {
        [] => String::new(),
        [one] => (*one).into(),
        [first, second, _, _, _, ..] => {
            format!("{first}, {second} and {} others", names.len() - 2)
        }
        [first @ .., last] => format!("{} and {last}", first.join(", ")),
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn message(time: i64, sender: &str, text: &str) -> Message {
        let (sender, text) = (sender.to_owned(), text.to_owned());
        Message { time, sender, text, is_unread: true, ..Message::default() }
    }

    fn keyed(time: i64, key: &str) -> Message {
        Message { key: Some(key.into()), ..message(time, "ben", key) }
    }

    fn texts(history: &History) -> Vec<&str> {
        history.messages().map(|message| message.text.as_str()).collect()
    }

    fn joined(nick: &str) -> Move {
        Move::Joined(nick.into())
    }

    fn left(nick: &str) -> Move {
        Move::Left { nick: nick.into(), reason: String::new() }
    }

    #[test]
    fn a_new_message_is_the_last_one_with_any_clock() {
        let mut history = History::default();
        for (time, text) in [(9, "a"), (3, "b"), (9, "c"), (10, "d")] {
            history.add(message(time, "ben", text));
        }
        assert_eq!(texts(&history), ["a", "b", "c", "d"]);
        assert_eq!(history.unread(), 4);
    }

    #[test]
    fn stored_messages_come_before_the_newer_ones_and_never_twice() {
        let mut history = History::default();
        history.add(message(100_000, "ben", "ok"));
        history.add(keyed(101_000, "b"));
        let batch = vec![
            message(50_000, "ben", "old"),
            message(99_000, "ben", "ok"),
            message(99_500, "ben", "ok"),
            keyed(101_000, "b"),
            message(101_000, "cara", "b"),
        ];
        assert_eq!(history.insert(batch.clone(), true), 3);
        assert_eq!(texts(&history), ["old", "ok", "ok", "b", "b"]);
        assert_eq!(history.insert(batch, true), 0);
        assert_eq!(history.add(keyed(101_000, "b")), None);
    }

    #[test]
    fn a_message_of_the_user_is_recognized_with_the_time_of_the_server() {
        let mut history = History::default();
        let own = |time, sender| Message { is_own: true, ..message(time, sender, "hi") };
        history.add(own(100_000, "ada"));
        assert_eq!(history.insert(vec![own(160_000, "ada_")], true), 0);
        assert_eq!(history.insert(vec![own(600_000, "ada")], true), 1);
    }

    #[test]
    fn the_read_position_decides_which_stored_message_is_unread() {
        let mut history = History::default();
        history.insert(vec![message(1, "ben", "a")], false);
        assert_eq!(history.unread(), 0, "the first messages of a channel are no news");
        history.insert(vec![message(20_000, "ben", "b")], true);
        assert_eq!(history.unread(), 1);
        assert!(history.see_time(20_000) && !history.see_time(20_000));
        history.insert(vec![message(15_000, "ben", "c"), message(30_000, "ben", "d")], true);
        assert_eq!(history.unread(), 1);
        let last = history.last().unwrap().id;
        assert_eq!(history.see(last), Some(30_000));
        assert_eq!(history.see(last), None);
        assert_eq!((history.unread(), history.read_up_to()), (0, Some(30_000)));
    }

    #[test]
    fn a_new_message_is_unread_although_its_clock_is_behind() {
        let mut history = History::default();
        history.see_time(50);
        let id = history.add(message(20, "ben", "a")).unwrap();
        assert_eq!(history.unread(), 1);
        history.see(id);
        assert_eq!((history.unread(), history.read_up_to()), (0, Some(50)));
    }

    #[test]
    fn only_the_newest_messages_stay_unless_the_user_loads_older_ones() {
        let mut history = History::default();
        history.set_start();
        for time in 0..=2_000 {
            history.add(message(time, "ben", "a"));
        }
        assert_eq!(history.messages().count(), LIMIT);
        assert_eq!(history.oldest(), Some(1));
        assert!(!history.is_start());
        let old = (0..500).map(|time| message(time - 1_000_000, "ben", "b")).collect();
        history.insert(old, true);
        history.add(message(3_000, "ben", "a"));
        assert_eq!(history.messages().count(), LIMIT + 500);
        history.shrink();
        assert_eq!(history.messages().count(), LIMIT);
    }

    #[test]
    fn a_gap_removes_the_messages_before_it() {
        let mut history = History::default();
        history.insert(vec![message(1, "ben", "a"), message(5, "ben", "b")], true);
        history.remove_before(5);
        assert_eq!(texts(&history), ["b"]);
    }

    #[test]
    fn people_who_come_and_leave_share_one_row() {
        let mut history = History::default();
        let first = history.pass(1, joined("ben"));
        assert!(matches!(first, Some(Passed::Changed(_))));
        for (change, text) in [
            (joined("cara"), "ben and cara joined"),
            (left("dora"), "ben and cara joined, dora left"),
            (left("ben"), "cara joined, dora left, ben joined and left"),
            (joined("dora"), "cara joined, ben joined and left"),
            (
                Move::Renamed { from: "dora".into(), to: "d".into() },
                "cara joined, ben joined and left, dora is now d",
            ),
        ] {
            assert_eq!(history.pass(2, change), first);
            assert_eq!(texts(&history), [text]);
        }
        history.add(message(3, "ben", "a"));
        history.pass(4, joined("ben"));
        assert_eq!(texts(&history).len(), 3);
        assert_eq!((history.unread(), history.last().unwrap().text.as_str()), (1, "a"));
    }

    #[test]
    fn a_person_who_returns_leaves_no_row() {
        let mut history = History::default();
        let Some(Passed::Changed(id)) = history.pass(1, left("ben")) else { panic!() };
        assert_eq!(history.pass(2, joined("ben")), Some(Passed::Removed(id)));
        assert!(history.is_empty());
    }

    #[test]
    fn one_person_leaves_with_a_reason_and_many_have_a_number() {
        let mut history = History::default();
        history.pass(1, Move::Left { nick: "ben".into(), reason: "Lunch".into() });
        assert_eq!(texts(&history), ["ben left: Lunch"]);
        for nick in ["cara", "dora", "emil"] {
            history.pass(1, left(nick));
        }
        assert_eq!(texts(&history), ["ben, cara, dora and emil left"]);
        history.pass(1, left("finn"));
        assert_eq!(texts(&history), ["ben, cara and 3 others left"]);
    }

    proptest! {
        #[test]
        fn no_message_is_twice_after_the_same_batch(
            new in proptest::collection::vec((0..20_000_i64, 0..3_usize), 0..12),
            old in proptest::collection::vec((0..20_000_i64, 0..3_usize), 0..12),
        ) {
            let batch = |list: &[(i64, usize)]| -> Vec<Message> {
                let text = |text: usize| ["a", "b", "c"][text];
                list.iter().map(|(time, own)| message(*time, "ben", text(*own))).collect()
            };
            let mut history = History::default();
            for message in batch(&new) {
                history.add(message);
            }
            history.insert(batch(&old), true);
            let count = history.messages().count();
            prop_assert!(count <= new.len() + old.len());
            prop_assert!(count >= new.len().max(old.len()));
        }
    }
}
