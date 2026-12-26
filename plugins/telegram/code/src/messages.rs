//! The messages between the buffers in the window and the client. Only [`Call::Answer`] contains a
//! secret, on its way to the client.

use std::fmt;
use std::rc::Rc;

pub use text_editor_interface::Secret;
use text_editor_interface::SelectedFile;
pub use text_editor_interface::chat::Reaction;
pub use text_editor_interface::clock::Time;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ChatId(pub i64);

/// The number of a message. A later message of the same chat has a higher number.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct MessageId(pub i32);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    pub id: u64,
    pub call: Call,
}

/// A request to the client.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Call {
    /// Requests the newest messages of a chat, or the ones before another message.
    Read { chat: ChatId, before: Option<MessageId> },
    /// Requests single messages, such as the originals of replies.
    Find { chat: ChatId, messages: Vec<MessageId> },
    /// Sends a message, or a reply to the message `original`.
    Send { chat: ChatId, text: String, original: Option<MessageId> },
    /// Replaces the text of a message of the user. The new version follows as an event.
    Edit { chat: ChatId, message: MessageId, text: String },
    /// Deletes a message for all people in the chat. This follows as an event.
    Delete { chat: ChatId, message: MessageId },
    /// Replaces the reaction of the user to a message, or removes it. The new reactions follow as an
    /// event.
    React { chat: ChatId, message: MessageId, emoji: Option<String> },
    /// The visible messages of other people that have reactions. Telegram does not announce changes to
    /// them, so the client requests them again and again until the next list. The client does not
    /// reply to this.
    Watch { chat: ChatId, messages: Vec<MessageId> },
    /// The window shows a chat up to this message.
    Seen { chat: ChatId, message: MessageId },
    /// Starts the sign-in, after [`State::SignedOut`]. The client requests each answer with
    /// [`Event::Question`], and the reply follows at the end. `Cancel` ends it.
    SignIn,
    /// Answers the last question of the sign-in. There is no reply.
    Answer { text: Secret },
    /// Ends the Telegram session and deletes the secrets on this computer.
    SignOut,
    /// Requests the pixels of a picture. The width and the height of the result are at most `size`.
    Picture { chat: ChatId, message: MessageId, size: [u32; 2] },
    /// Saves the picture or the file of a message in the folder for downloads.
    Save { chat: ChatId, message: MessageId },
    /// Plays a voice message. The reply follows when it ends.
    Play { chat: ChatId, message: MessageId },
    /// Sends a file of the user. The text is its caption.
    SendFile {
        chat: ChatId,
        file: Rc<SelectedFile>,
        form: Form,
        text: String,
        original: Option<MessageId>,
    },
    /// Starts to record a voice message. The reply follows at the end of the recording.
    Record,
    /// Ends the recording that the request with this ID started, and sends it.
    SendVoice { chat: ChatId, recording: u64, original: Option<MessageId> },
    /// Cancels the request with this ID, which gets the reply [`Problem::Canceled`]. A recording is
    /// deleted, also after its end. There is no reply to the cancellation.
    Cancel { id: u64 },
}

/// The form in which Telegram shows a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Form {
    /// A picture in the chat, which Telegram compresses.
    Picture,
    /// An unchanged file.
    File,
}

/// A message of the client.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FromTelegram {
    Reply(Reply),
    Event(Event),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reply {
    pub id: u64,
    pub result: Result<Answer, Problem>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer {
    /// Messages of a chat, from the oldest to the newest.
    Messages {
        messages: Vec<Message>,
        /// Whether these are the first messages of the chat.
        is_start: bool,
    },
    /// The requested single messages. The deleted ones are missing.
    Found(Vec<Message>),
    /// Telegram has received the message. If it is `None`, the message follows as an event.
    Sent(Option<Message>),
    Done,
    /// The pixels of a picture, with one byte each for red, green, blue and alpha.
    Picture {
        size: [u32; 2],
        pixels: Vec<u8>,
    },
    /// A recording has ended because of a problem with the device. The part until then can be sent.
    Stopped {
        reason: String,
    },
    /// The path of a saved file.
    Saved {
        path: String,
    },
}

/// A message of the client that is not a reply.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    State(State),
    /// A question of the sign-in.
    Question(Question),
    /// A line about the sign-in for the user.
    Note(String),
    /// All chats, in the order of the list.
    Chats(Vec<Chat>),
    /// A new message, or the new version of an edited one.
    Message {
        chat: ChatId,
        message: Message,
    },
    /// The new reactions to a message, which replace the old ones.
    Reactions {
        chat: ChatId,
        message: MessageId,
        reactions: Vec<Reaction>,
    },
    Deleted {
        chat: ChatId,
        messages: Vec<MessageId>,
    },
    /// Messages of a chat are missing after a lost connection. The window reads the chat again.
    Outdated {
        chat: ChatId,
    },
    /// The progress of the request with this ID, in bytes for a file and in milliseconds for a voice
    /// message. `total` is `None` for a voice message.
    Progress {
        id: u64,
        done: u64,
        total: Option<u64>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    Connecting,
    Online,
    /// The reason for the missing connection. The client connects again automatically.
    Offline(String),
    /// The user is not signed in on this computer. The client waits for `SignIn`.
    SignedOut,
    /// The client ends for another reason.
    Failed(String),
}

/// A question of the sign-in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Question {
    ApiId,
    ApiHash,
    Phone,
    Code,
    Password { hint: Option<String> },
}

impl Question {
    /// Returns the label of the prompt.
    pub fn text(&self) -> String {
        match self {
            Self::ApiId => "`api_id` (RET without one opens the web page): ".into(),
            Self::ApiHash => "`api_hash` (hidden): ".into(),
            Self::Phone => "Phone number with + and the country code: ".into(),
            Self::Code => "Code from Telegram: ".into(),
            Self::Password { hint: Some(hint) } if !hint.is_empty() => {
                format!("Password (hidden, your hint is \"{hint}\"): ")
            }
            Self::Password { .. } => "Password (hidden): ".into(),
        }
    }

    /// Whether the prompt hides the answer.
    pub const fn is_hidden(&self) -> bool {
        matches!(self, Self::ApiHash | Self::Password { .. })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chat {
    pub id: ChatId,
    pub name: String,
    pub kind: ChatKind,
    /// The number of unread messages.
    pub unread: u32,
    pub is_muted: bool,
    /// The time of the last message if it is from today, or else its date.
    pub when: String,
    pub last: Option<Message>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChatKind {
    Person,
    Group,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    pub id: MessageId,
    pub sender: String,
    pub is_own: bool,
    pub time: Time,
    pub content: Content,
    /// The text of the message, or the caption of a picture or a file.
    pub text: String,
    /// The message that this one is a reply to.
    pub original: Option<Original>,
    pub is_edited: bool,
    pub reactions: Vec<Reaction>,
}

/// The original message of a reply.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Original {
    pub id: MessageId,
    /// The part that the reply quotes, or an empty string for the whole message.
    pub quote: String,
}

impl Original {
    /// Returns the original of a reply to a whole message.
    pub const fn whole(id: MessageId) -> Self {
        Self { id, quote: String::new() }
    }
}

/// The content of a message besides its text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Content {
    Text,
    /// A picture with its width and its height in pixels.
    Picture {
        size: [u32; 2],
    },
    File {
        kind: FileKind,
        /// The name is empty if the message does not contain one.
        name: String,
        /// The size in bytes.
        size: u64,
    },
    Voice {
        seconds: u32,
    },
    /// An event in the chat, such as a new member. The text describes it.
    Notice,
    /// The name of a kind of content that the editor does not support.
    Other(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileKind {
    Plain,
    Sound,
    Video,
    VideoMessage,
    Animation,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Problem {
    UnknownChat,
    Offline,
    SignedOut,
    /// The text is longer than Telegram allows for one message.
    TooLong,
    /// The connection was lost, and Telegram may or may not have received the message.
    Unsure,
    /// The reason of an error that Telegram returned.
    Refused(String),
    System(String),
    /// The user has canceled the request.
    Canceled,
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::UnknownChat => "This chat is not in the list",
            Self::Offline => "There is no connection to Telegram",
            Self::SignedOut => "You are not signed in to Telegram",
            Self::TooLong => "The message is longer than 4096 characters",
            Self::Unsure => {
                "Telegram did not respond. Check whether the message was sent before you send it \
                 again"
            }
            Self::Refused(reason) | Self::System(reason) => reason,
            Self::Canceled => "The request was canceled",
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hint_for_the_password_shows_only_when_there_is_one() {
        let text = |hint: Option<&str>| Question::Password { hint: hint.map(str::to_owned) }.text();
        assert_eq!(text(None), text(Some("")));
        assert!(text(Some("cat")).contains("\"cat\""));
    }

    #[test]
    fn no_debug_output_shows_an_answer() {
        let request = Request { id: 1, call: Call::Answer { text: Secret("cat".into()) } };
        assert!(!format!("{request:?}").contains("cat"));
    }
}
