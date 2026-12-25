//! The messages between the window and the program for Telegram. They go in the frames of the host,
//! and none of them holds a secret.

use serde::{Deserialize, Serialize};

pub const VERSION: u32 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ChatId(pub i64);

/// The number of a message. In one chat, a later message has a higher one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct MessageId(pub i32);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    pub id: u64,
    pub call: Call,
}

/// What the window asks for. `Hello` stays the first entry, so that any two versions can compare.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Call {
    Hello {
        version: u32,
    },
    /// Asks for the newest messages of a chat, or for those before another one.
    Read {
        chat: ChatId,
        before: Option<MessageId>,
    },
    Send {
        chat: ChatId,
        text: String,
    },
    /// The pane with the cursor shows a chat up to this message.
    Seen {
        chat: ChatId,
        message: MessageId,
    },
    /// Ends the session at Telegram and deletes the secrets of this computer.
    SignOut,
}

/// All that the program sends. `Reply` stays the first entry.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FromTelegram {
    Reply(Reply),
    Event(Event),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reply {
    pub id: u64,
    pub result: Result<Answer, Problem>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Answer {
    Hello {
        version: u32,
    },
    /// Some messages of a chat, with the oldest one first.
    Messages {
        messages: Vec<Message>,
        /// The chat has no message before these.
        is_start: bool,
    },
    /// Telegram has the message. Without it, it comes as an event.
    Sent(Option<Message>),
    Done,
}

/// What the program tells without a call for it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Event {
    State(State),
    /// All chats, in the order for the user.
    Chats(Vec<Chat>),
    /// A new message, or the new form of one with the same number.
    Message {
        chat: ChatId,
        message: Message,
    },
    Deleted {
        chat: ChatId,
        messages: Vec<MessageId>,
    },
    /// Messages of a chat are missing after a time without a connection. The window reads the chat
    /// again and drops what it had.
    Outdated {
        chat: ChatId,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum State {
    Connecting,
    Online,
    /// Why there is no connection. The program tries again by itself.
    Offline(String),
    /// The program ends, because nobody is signed in on this computer.
    SignedOut,
    /// The program ends for another reason.
    Failed(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Chat {
    pub id: ChatId,
    pub name: String,
    pub kind: ChatKind,
    /// The number of messages that the user has not seen.
    pub unread: u32,
    pub is_muted: bool,
    /// When the last message came, in short: a time of today, or else a day.
    pub when: String,
    pub last: Option<Message>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChatKind {
    Person,
    Group,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Message {
    pub id: MessageId,
    pub sender: String,
    pub is_own: bool,
    pub time: Time,
    pub content: Content,
    /// The words of the message, or the ones below a picture or a file.
    pub text: String,
}

/// A time of this computer, in words.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Time {
    /// Such as `Friday, 25 December 2026`.
    pub day: String,
    /// Such as `14:02`.
    pub clock: String,
}

/// What a message brings besides its words.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Content {
    Text,
    Picture,
    File {
        name: String,
    },
    Voice {
        seconds: u32,
    },
    /// Something that happened in the chat, such as a new member. The text tells what.
    Notice,
    /// The name of a kind that the editor does not show.
    Other(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Problem {
    Version {
        program: u32,
    },
    NoHello,
    UnknownChat,
    Offline,
    SignedOut,
    /// The text has more characters than Telegram takes in one message.
    TooLong,
    /// The connection broke, and the message can be at Telegram or not.
    Unsure,
    /// What Telegram says against it.
    Refused(String),
    System(String),
}

/// How many chats have new messages. A muted one does not count.
pub fn chats_with_news(chats: &[Chat]) -> usize {
    chats.iter().filter(|chat| chat.unread > 0 && !chat.is_muted).count()
}
