//! Telegram as the rest of the program sees it. The tests have a made-up one.

use std::fmt;

use text_editor_telegram_protocol::{ChatId, ChatKind, Content, MessageId};

use crate::secrets::{Identity, Session};

/// A chat as Telegram lists it. Times are seconds since 1970.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dialog {
    pub id: ChatId,
    pub name: String,
    pub kind: ChatKind,
    pub unread: u32,
    /// The user has seen all messages up to this one.
    pub read_up_to: MessageId,
    /// Without a time, the setting for all people or all groups counts.
    pub muted_until: Option<i64>,
    pub is_pinned: bool,
    pub is_archived: bool,
    /// The chat counts its messages by itself. All others share their numbers.
    pub has_own_numbers: bool,
    pub last: Option<Message>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    pub id: MessageId,
    pub sender: String,
    pub is_own: bool,
    pub time: i64,
    pub content: Content,
    pub text: String,
}

/// Until when chats without a setting of their own are muted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Muted {
    pub people: i64,
    pub groups: i64,
}

/// All chats, with the newest one first.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Listing {
    pub dialogs: Vec<Dialog>,
    pub muted: Muted,
}

/// What Telegram tells by itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum News {
    Message {
        chat: ChatId,
        message: Message,
    },
    Edited {
        chat: ChatId,
        message: Message,
    },
    /// Without a chat, it is one of those that share their numbers.
    Deleted {
        chat: Option<ChatId>,
        messages: Vec<MessageId>,
    },
    /// The user has read a chat, maybe on another device.
    Read {
        chat: ChatId,
        up_to: MessageId,
        unread: u32,
    },
    Muted {
        whom: Whom,
        until: Option<i64>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Whom {
    Chat(ChatId),
    People,
    Groups,
}

/// Why something did not work.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    Offline(String),
    /// Telegram does not know the session any more.
    SignedOut,
    /// What Telegram says against it.
    Refused(String),
    /// A connection of this program cannot work again.
    Broken(String),
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Offline(reason) => write!(f, "There is no connection to Telegram: {reason}"),
            Self::SignedOut => f.write_str("Nobody is signed in"),
            Self::Refused(reason) | Self::Broken(reason) => f.write_str(reason),
        }
    }
}

/// What a step of the sign-in leads to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    Done,
    /// The user also has a password. The hint is the one that they wrote for it.
    Password {
        hint: Option<String>,
    },
    Wrong,
}

/// A connection to Telegram with one identity. Everything runs on one thread.
#[expect(async_fn_in_trait, reason = "no caller needs to move the futures to another thread")]
pub trait Telegram {
    /// What the next start needs to go on without a sign-in.
    fn session(&self) -> Session;

    async fn is_signed_in(&self) -> Result<bool, Failure>;

    /// Lets Telegram send a code to the user.
    async fn ask_for_code(&self, phone: &str) -> Result<(), Failure>;

    async fn enter_code(&self, code: &str) -> Result<Step, Failure>;

    async fn enter_password(&self, password: &str) -> Result<Step, Failure>;

    /// Ends the session, so that its key is worth nothing.
    async fn sign_out(&self) -> Result<(), Failure>;

    async fn list(&self) -> Result<Listing, Failure>;

    /// The newest messages of a chat, or those before another one, with the oldest one first.
    async fn messages(
        &self,
        chat: ChatId,
        before: Option<MessageId>,
        count: usize,
    ) -> Result<Vec<Message>, Failure>;

    /// Sends a text. Without a message in the answer, it comes as news.
    async fn send(&self, chat: ChatId, text: &str) -> Result<Option<Message>, Failure>;

    /// Tells the other devices and the sender that the user has seen a chat up to a message.
    async fn mark_read(&self, chat: ChatId, up_to: MessageId) -> Result<(), Failure>;

    /// Waits for the next news.
    async fn news(&self) -> Result<News, Failure>;
}

/// Where connections come from.
pub trait Connect {
    type Telegram: Telegram;

    /// Fails with `SignedOut` when nothing can come of the session.
    fn connect(
        &self,
        identity: &Identity,
        session: Option<&Session>,
    ) -> Result<Self::Telegram, Failure>;
}
