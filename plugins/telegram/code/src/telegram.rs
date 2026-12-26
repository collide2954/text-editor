//! The interface to Telegram. The tests implement it without a network.

use std::fmt;
use std::time::Duration;

use tokio::io::AsyncRead;

use crate::messages::{ChatId, ChatKind, Content, MessageId, Original};
use crate::secrets::{Identity, Session};

/// A chat in the list of Telegram. Times are seconds since 1970.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dialog {
    pub id: ChatId,
    pub name: String,
    pub kind: ChatKind,
    pub unread: u32,
    /// The last message that the user has read.
    pub read_up_to: MessageId,
    /// `None` if the setting for all people or all groups applies.
    pub muted_until: Option<i64>,
    pub is_pinned: bool,
    pub is_archived: bool,
    /// Whether the chat numbers its own messages. All other chats share one sequence of numbers.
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
    pub original: Option<Original>,
    pub is_edited: bool,
    pub reactions: Vec<Reaction>,
}

/// The reactions to a message with the same emoji.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reaction {
    pub emoji: String,
    pub count: u32,
    /// Whether one of them is from the user. Some updates do not contain this.
    pub is_own: Option<bool>,
}

/// The end of the mute for chats without their own setting.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Muted {
    pub people: i64,
    pub groups: i64,
}

/// All chats, from the newest to the oldest.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Listing {
    pub dialogs: Vec<Dialog>,
    pub muted: Muted,
}

/// An update from Telegram.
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
    /// The new reactions to a message, which replace the old ones.
    Reactions {
        chat: ChatId,
        message: MessageId,
        reactions: Vec<Reaction>,
    },
    /// The chat is `None` if it shares its numbers with other chats.
    Deleted {
        chat: Option<ChatId>,
        messages: Vec<MessageId>,
    },
    /// The user has read a chat, here or on another device.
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

/// The reason of a failed request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    Offline(String),
    /// The session has ended.
    SignedOut,
    /// The reason of an error that Telegram returned.
    Refused(String),
    /// An error that a new connection cannot repair.
    Broken(String),
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Offline(reason) => write!(f, "There is no connection to Telegram: {reason}"),
            Self::SignedOut => f.write_str("You are not signed in to Telegram"),
            Self::Refused(reason) | Self::Broken(reason) => f.write_str(reason),
        }
    }
}

/// The result of a step of the sign-in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    Done,
    /// The account also has a password, with an optional hint.
    Password {
        hint: Option<String>,
    },
    Wrong,
}

/// The part of an attachment to download.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    /// A version of a picture that is at least as large as this size, if there is one.
    Picture([u32; 2]),
    /// The whole file, or the largest version of a picture.
    File,
}

/// The attachment of a message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attachment {
    /// The name is empty if the message does not contain one.
    pub name: String,
    /// The type of the file, such as `video/mp4`.
    pub media_type: String,
    /// The size in bytes.
    pub size: u64,
    /// The time of the message.
    pub time: i64,
}

/// Some messages of a chat, from the oldest to the newest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Page {
    pub messages: Vec<Message>,
    /// Whether there are no messages before them.
    pub is_start: bool,
}

/// An attachment during its download.
#[expect(async_fn_in_trait, reason = "no caller needs to move the futures to another thread")]
pub trait Download {
    fn attachment(&self) -> &Attachment;

    /// Returns the next bytes, or `None` at the end.
    async fn next(&mut self) -> Result<Option<Vec<u8>>, Failure>;
}

/// The content of a file for an upload.
pub type Source<'a> = &'a mut (dyn AsyncRead + Unpin);

/// The form in which Telegram shows an uploaded file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Media {
    Picture,
    File,
    Voice {
        length: Duration,
        /// The volume over time, in the format of Telegram.
        waveform: Vec<u8>,
    },
}

/// A connection to Telegram. All of its work runs on one thread.
#[expect(async_fn_in_trait, reason = "no caller needs to move the futures to another thread")]
pub trait Telegram {
    type Download: Download;
    /// An uploaded file that is not sent yet.
    type Uploaded;

    /// Returns the session, with which the next start works without a sign-in.
    fn session(&self) -> Session;

    async fn is_signed_in(&self) -> Result<bool, Failure>;

    /// Requests a code, which Telegram sends to the user.
    async fn ask_for_code(&self, phone: &str) -> Result<(), Failure>;

    async fn enter_code(&self, code: &str) -> Result<Step, Failure>;

    async fn enter_password(&self, password: &str) -> Result<Step, Failure>;

    /// Ends the session, so that its key is no longer valid.
    async fn sign_out(&self) -> Result<(), Failure>;

    async fn list(&self) -> Result<Listing, Failure>;

    /// Returns the newest messages of a chat, or the ones before another message, from the oldest to
    /// the newest.
    async fn messages(
        &self,
        chat: ChatId,
        before: Option<MessageId>,
        count: usize,
    ) -> Result<Page, Failure>;

    /// Returns single messages. The deleted ones are missing.
    async fn find(&self, chat: ChatId, messages: &[MessageId]) -> Result<Vec<Message>, Failure>;

    /// Sends a message, or a reply to the message `original`. If the result is `None`, the message
    /// follows as an update.
    async fn send(
        &self,
        chat: ChatId,
        text: &str,
        original: Option<MessageId>,
    ) -> Result<Option<Message>, Failure>;

    /// Replaces the text of a message, or the caption of its file.
    async fn edit(&self, chat: ChatId, message: MessageId, text: &str) -> Result<(), Failure>;

    /// Deletes a message for all people in the chat.
    async fn delete(&self, chat: ChatId, message: MessageId) -> Result<(), Failure>;

    /// Replaces the reaction of the user to a message, or removes it.
    async fn react(
        &self,
        chat: ChatId,
        message: MessageId,
        emoji: Option<&str>,
    ) -> Result<(), Failure>;

    /// Returns the present reactions to messages.
    async fn reactions(
        &self,
        chat: ChatId,
        messages: &[MessageId],
    ) -> Result<Vec<(MessageId, Vec<Reaction>)>, Failure>;

    /// Starts the download of an attachment.
    async fn download(
        &self,
        chat: ChatId,
        message: MessageId,
        part: Part,
    ) -> Result<Self::Download, Failure>;

    /// Uploads `size` bytes under a name.
    async fn upload(
        &self,
        source: Source<'_>,
        name: String,
        size: u64,
    ) -> Result<Self::Uploaded, Failure>;

    /// Sends an uploaded file with a caption. The result is the same as that of `send`.
    async fn send_file(
        &self,
        chat: ChatId,
        file: Self::Uploaded,
        media: Media,
        text: &str,
        original: Option<MessageId>,
    ) -> Result<Option<Message>, Failure>;

    /// Marks a voice message as played, also on other devices and for the sender.
    async fn mark_played(&self, chat: ChatId, message: MessageId) -> Result<(), Failure>;

    /// Marks a chat as read up to a message, also on other devices and for the sender.
    async fn mark_read(&self, chat: ChatId, up_to: MessageId) -> Result<(), Failure>;

    /// Waits for the next update.
    async fn news(&self) -> Result<News, Failure>;
}

/// A factory for connections.
pub trait Connect {
    type Telegram: Telegram;

    /// Fails with `SignedOut` if the session is not usable.
    fn connect(
        &self,
        identity: &Identity,
        session: Option<&Session>,
    ) -> Result<Self::Telegram, Failure>;
}
