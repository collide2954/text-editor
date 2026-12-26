use std::collections::BTreeMap;

use crate::history::History;
use crate::server::Server;

/// A network of the user. For a bouncer with several networks, each of them has its own number.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NetworkId(pub u32);

/// A channel or a conversation of a network.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ChatId {
    pub network: NetworkId,
    pub number: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ChatKind {
    /// The messages of the server. Each network has one.
    Server,
    Channel,
    /// The private messages with one person.
    Person,
}

/// A person in a channel.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Member {
    pub nick: String,
    /// The signs of the rights, such as `@` for an operator.
    pub signs: String,
    pub is_away: bool,
}

/// A request for stored messages without an answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Request {
    /// The newest ones. `is_first` is set if there was no message to continue from.
    Latest {
        limit: usize,
        is_first: bool,
    },
    Older,
}

#[derive(Clone, Debug)]
pub struct Chat {
    pub id: ChatId,
    pub kind: ChatKind,
    pub name: String,
    pub topic: String,
    /// Whether the user is in the channel. For the other kinds, this is always set.
    pub is_joined: bool,
    /// Whether the person is away, if the server has said it.
    pub is_away: bool,
    pub history: History,
    pub(crate) members: BTreeMap<String, Member>,
    /// Whether the next list of names replaces the old one.
    pub(crate) has_old_names: bool,
    pub(crate) request: Option<Request>,
    /// The time of the oldest line that the server has sent, which can be one that is not shown.
    pub(crate) oldest: Option<i64>,
    /// The account of the person, after a message with this information.
    pub(crate) account: Option<String>,
    /// The time of a read position that the server does not have yet.
    pub(crate) unsent_position: Option<i64>,
}

impl Chat {
    pub(crate) fn new(id: ChatId, kind: ChatKind, name: String) -> Self {
        Self {
            id,
            kind,
            name,
            topic: String::new(),
            is_joined: kind != ChatKind::Channel,
            is_away: false,
            history: History::default(),
            members: BTreeMap::new(),
            has_old_names: true,
            request: None,
            oldest: None,
            account: None,
            unsent_position: None,
        }
    }

    /// Returns the people in a channel in the order of their nicks.
    pub fn members(&self) -> impl Iterator<Item = &Member> {
        self.members.values()
    }

    /// Whether stored messages are requested, which come later.
    pub const fn is_loading(&self) -> bool {
        self.request.is_some()
    }

    /// Whether the chat needs the attention of the user. A channel does only if a message contains
    /// the nick of the user.
    pub fn has_news(&self) -> bool {
        match self.kind {
            ChatKind::Person => self.history.unread() > 0,
            ChatKind::Channel | ChatKind::Server => self.history.mentions() > 0,
        }
    }

    pub(crate) fn sort_members(&mut self, server: &Server) {
        let members = std::mem::take(&mut self.members).into_values();
        self.members = members.map(|member| (server.case.fold(&member.nick), member)).collect();
    }
}
