//! The inputs of the client from the host, and its outputs.

use std::fmt;

use text_editor_interface::{ConnectionId, Secret};

use crate::chat::ChatId;
use crate::history::MessageId;
use crate::settings::Fingerprint;

/// A message of the user on its way.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SendId(pub u64);

/// The reason for which the host has closed a connection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Closed {
    /// The connection failed or ended. The text is for the user.
    Failed(String),
    /// The certificate of the server is not valid.
    Certificate { fingerprint: Fingerprint, reason: String },
}

/// Something that the host reports.
#[derive(Clone, PartialEq, Eq)]
pub enum Input {
    Opened(ConnectionId),
    Received(ConnectionId, Vec<u8>),
    /// The oldest [`Output::Send`] of this connection is written.
    Written(ConnectionId),
    Closed(ConnectionId, Closed),
    /// The answer to [`Output::LoadPassword`] with the same name, or a message for the user.
    Password(String, Result<Option<Secret>, String>),
    /// The time of [`Client::next_tick`] has come.
    Tick,
    /// Whether at least one window is open. Without one, the connections stay.
    Watched(bool),
}

/// The received bytes can contain a password, so only their number is shown.
impl fmt::Debug for Input {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Opened(id) => write!(f, "Opened({})", id.0),
            Self::Received(id, bytes) => write!(f, "Received({}, {} bytes)", id.0, bytes.len()),
            Self::Written(id) => write!(f, "Written({})", id.0),
            Self::Closed(id, reason) => write!(f, "Closed({}, {reason:?})", id.0),
            Self::Password(name, result) => write!(f, "Password({name:?}, {result:?})"),
            Self::Tick => f.write_str("Tick"),
            Self::Watched(is_watched) => write!(f, "Watched({is_watched})"),
        }
    }
}

/// Something that the host has to do.
#[derive(Clone, PartialEq, Eq)]
pub enum Output {
    /// Open a connection. A certificate that is not valid is only accepted if it is this one.
    Connect {
        connection: ConnectionId,
        host: String,
        port: u16,
        tls: bool,
        certificate: Option<Fingerprint>,
    },
    Send(ConnectionId, Vec<u8>),
    /// Close a connection after all bytes for it are written.
    Close(ConnectionId),
    /// Load an entry of the keyring.
    LoadPassword(String),
    SavePassword(String, Secret),
    DeletePassword(String),
    /// Save [`Client::settings`].
    SaveSettings,
    /// Save [`Client::positions`].
    SavePositions,
    Changed(Change),
}

/// The bytes to send can contain a password, so only their number is shown.
impl fmt::Debug for Output {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Connect { connection, host, port, tls, .. } => {
                write!(f, "Connect({}, {host}:{port}, tls: {tls})", connection.0)
            }
            Self::Send(id, bytes) => write!(f, "Send({}, {} bytes)", id.0, bytes.len()),
            Self::Close(id) => write!(f, "Close({})", id.0),
            Self::LoadPassword(name) => write!(f, "LoadPassword({name:?})"),
            Self::SavePassword(name, _) => write!(f, "SavePassword({name:?})"),
            Self::DeletePassword(name) => write!(f, "DeletePassword({name:?})"),
            Self::SaveSettings => f.write_str("SaveSettings"),
            Self::SavePositions => f.write_str("SavePositions"),
            Self::Changed(change) => write!(f, "Changed({change:?})"),
        }
    }
}

/// A change of the data that a window shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    /// The networks, the chats or their numbers of unread messages.
    List,
    /// A message is new or has changed.
    Message {
        chat: ChatId,
        message: MessageId,
    },
    Removed {
        chat: ChatId,
        message: MessageId,
    },
    /// The stored messages of a chat, or the end of a request for them.
    History(ChatId),
    /// The chat that the user has asked for is ready.
    Opened(ChatId),
    /// The chat does not exist anymore.
    Gone(ChatId),
    Sent(SendId),
    NotSent {
        id: SendId,
        reason: String,
        /// The part of the input that was not sent.
        rest: String,
        /// Whether the server can have received the start of the rest.
        is_unsure: bool,
    },
}

/// The reason for which a request of the user is not possible.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Problem {
    NoChat,
    Offline,
    NotJoined,
    /// The chat is not a channel.
    NoChannel,
    /// Only commands are possible in the messages of a server.
    NotInServer,
    /// The text is empty.
    Empty,
    UnknownCommand(String),
    /// The correct form of the command.
    Usage(String),
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoChat => f.write_str("This chat does not exist anymore"),
            Self::Offline => f.write_str("The network is not connected"),
            Self::NotJoined => f.write_str("You are not in this channel. /join enters it"),
            Self::NoChannel => f.write_str("This works only in a channel"),
            Self::NotInServer => f.write_str("Only commands work here, such as /join"),
            Self::Empty => f.write_str("There is no text"),
            Self::UnknownCommand(name) => {
                write!(f, "There is no command /{name}. Start the message with // to send a slash")
            }
            Self::Usage(usage) => write!(f, "Usage: {usage}"),
        }
    }
}

/// The state of a network.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    /// The user has closed the connection.
    Stopped,
    Connecting,
    Online,
    /// The connection to the bouncer is open, but the bouncer has none to the network.
    Unreachable(String),
    /// The connection was lost, and the next attempt is at this time.
    Waiting {
        reason: String,
        until: i64,
    },
    /// The connection is not possible until the user changes something.
    Failed(String),
    /// The certificate is not valid. [`Client::trust`] accepts it.
    Untrusted {
        fingerprint: Fingerprint,
        reason: String,
    },
}
