//! The real Telegram, through the library `grammers`.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::fmt;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddrV4, SocketAddrV6};
use std::sync::Arc;

use grammers_client::client::{LoginToken, PasswordToken, UpdateStream};
use grammers_client::message::{InputMessage, Message as RawMessage};
use grammers_client::peer::{Dialog as RawDialog, Peer};
use grammers_client::sender::{ConnectionParams, RpcError, UpdatesConfiguration};
use grammers_client::session::storages::MemorySession;
use grammers_client::session::types::{
    DcOption, PeerId, PeerKind, PeerRef, UpdateState, UpdatesState,
};
use grammers_client::session::updates::UpdatesLike;
use grammers_client::session::{Session as _, SessionData};
use grammers_client::update::Update;
use grammers_client::{Client, InvocationError, SenderPool, SignInError, tl};
use grammers_mtproto::transport::Error as TransportError;
use serde::{Deserialize, Serialize};
use text_editor_telegram_protocol::{ChatId, ChatKind, Content, MessageId};
use tokio::sync::Mutex;
use tokio::sync::mpsc::Receiver;
use tokio::task::JoinHandle;

use crate::secrets::{Identity, Session};
use crate::telegram::{
    Connect, Dialog, Failure, Listing, Message, Muted, News, Step, Telegram, Whom,
};

/// The highest number of a data center that is looked at.
const LAST_CENTER: i32 = 20;

/// Connects to the servers of Telegram.
#[derive(Clone, Copy, Debug, Default)]
pub struct Grammers;

/// The form of a session in the store: the home of the user and the key for each data center.
#[derive(Serialize, Deserialize)]
struct Keys {
    home: i32,
    centers: Vec<Center>,
}

#[derive(Serialize, Deserialize)]
struct Center {
    id: i32,
    v4: (Ipv4Addr, u16),
    v6: (Ipv6Addr, u16),
    key: Vec<u8>,
}

fn encode(session: &MemorySession) -> Session {
    let center = |id| {
        let DcOption { id, ipv4, ipv6, auth_key } = session.dc_option(id).ok()??;
        let (v4, v6) = ((*ipv4.ip(), ipv4.port()), (*ipv6.ip(), ipv6.port()));
        Some(Center { id, v4, v6, key: auth_key?.to_vec() })
    };
    let centers = (1..=LAST_CENTER).filter_map(center).collect();
    let keys = Keys { home: session.home_dc_id().unwrap_or_default(), centers };
    Session(postcard::to_stdvec(&keys).unwrap_or_default())
}

fn decode(session: &Session) -> Option<SessionData> {
    let Keys { home, centers } = postcard::from_bytes(&session.0).ok()?;
    let mut data = SessionData { home_dc: home, ..SessionData::default() };
    for Center { id, v4, v6, key } in centers {
        let option = DcOption {
            id,
            ipv4: SocketAddrV4::new(v4.0, v4.1),
            ipv6: SocketAddrV6::new(v6.0, v6.1, 0, 0),
            auth_key: Some(key.try_into().ok()?),
        };
        data.dc_options.insert(id, option);
    }
    let has_key = data.dc_options.get(&home).is_some_and(|home| home.auth_key.is_some());
    has_key.then_some(data)
}

/// One connection to Telegram.
pub struct Connection {
    client: Client,
    session: Arc<MemorySession>,
    api_hash: String,
    runner: JoinHandle<()>,
    login: RefCell<Option<LoginToken>>,
    password: RefCell<Option<PasswordToken>>,
    /// The way of the updates, until the first list starts the stream of them.
    updates: RefCell<Option<Receiver<UpdatesLike>>>,
    stream: Mutex<Option<UpdateStream>>,
    /// How Telegram finds each chat of the list.
    peers: RefCell<HashMap<ChatId, PeerRef>>,
    /// Whether the settings for all people and all groups are known.
    muted: Cell<Option<Muted>>,
}

impl fmt::Debug for Connection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Connection")
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.client.disconnect();
    }
}

impl Connect for Grammers {
    type Telegram = Connection;

    fn connect(
        &self,
        identity: &Identity,
        session: Option<&Session>,
    ) -> Result<Connection, Failure> {
        let data = match session {
            Some(session) => decode(session).ok_or(Failure::SignedOut)?,
            None => SessionData::default(),
        };
        let session = Arc::new(MemorySession::from(data));
        // Telegram shows this in the list of the devices of the user.
        let parameters = ConnectionParams {
            device_model: "text-editor".into(),
            app_version: env!("CARGO_PKG_VERSION").into(),
            ..ConnectionParams::default()
        };
        let pool =
            SenderPool::with_configuration(Arc::clone(&session), identity.api_id, parameters);
        Ok(Connection {
            client: Client::new(pool.handle),
            session,
            api_hash: identity.api_hash.clone(),
            runner: tokio::spawn(pool.runner.run()),
            login: RefCell::default(),
            password: RefCell::default(),
            updates: RefCell::new(Some(pool.updates)),
            stream: Mutex::default(),
            peers: RefCell::default(),
            muted: Cell::default(),
        })
    }
}

/// What the user reads about an answer of Telegram that is an error.
fn refusal(error: &RpcError) -> String {
    let pause = error.value.unwrap_or_default();
    match error.name.as_str() {
        "FLOOD_WAIT" | "FLOOD_PREMIUM_WAIT" => {
            format!("Telegram wants a pause of {pause} seconds")
        }
        "SLOWMODE_WAIT" => format!("This group takes the next message in {pause} seconds"),
        "PEER_FLOOD" => "Telegram limits this account for a time".into(),
        "CHAT_WRITE_FORBIDDEN" | "CHAT_SEND_PLAIN_FORBIDDEN" | "CHAT_RESTRICTED" => {
            "You cannot write in this chat".into()
        }
        "USER_IS_BLOCKED" | "YOU_BLOCKED_USER" => "One of you has blocked the other".into(),
        "INPUT_USER_DEACTIVATED" => "This account was deleted".into(),
        "CHANNEL_PRIVATE" | "CHAT_FORBIDDEN" => "You are not in this group any more".into(),
        "API_ID_INVALID" => "The api_id and the api_hash do not belong together".into(),
        "PHONE_NUMBER_INVALID" => "Telegram does not know this phone number".into(),
        "PHONE_NUMBER_BANNED" => "Telegram has locked this phone number".into(),
        "PHONE_CODE_EXPIRED" => "The code is too old".into(),
        name => format!("Telegram refuses this with {name}"),
    }
}

/// Whether the key of the session is worth nothing any more.
fn is_over(error: &RpcError) -> bool {
    error.code == 401 || error.name == "AUTH_KEY_DUPLICATED"
}

fn failure(error: &InvocationError) -> Failure {
    match error {
        InvocationError::Rpc(error) if is_over(error) => Failure::SignedOut,
        // Telegram does not know the key at all.
        InvocationError::Transport(TransportError::BadStatus { status: 404 }) => Failure::SignedOut,
        // The server has a problem of its own.
        InvocationError::Rpc(error) if error.code >= 500 || error.code < 0 => {
            Failure::Offline(format!("Telegram has a problem, {}", error.name))
        }
        InvocationError::Rpc(error) => Failure::Refused(refusal(error)),
        InvocationError::Io(error) => Failure::Offline(error.to_string()),
        InvocationError::Session(_) => Failure::Broken("The session is damaged".into()),
        other => Failure::Offline(other.to_string()),
    }
}

fn id_of(peer: PeerId) -> ChatId {
    ChatId(peer.bot_api_dialog_id_unchecked())
}

fn name_of(peer: &Peer) -> String {
    let name = match peer {
        Peer::User(user) if user.deleted() => "Deleted account".into(),
        Peer::User(user) => user.full_name(),
        other => other.name().unwrap_or_default().to_owned(),
    };
    if name.trim().is_empty() { "No name".into() } else { name }
}

/// Keeps people and groups. Channels and communities stay out.
fn kind_of(peer: &Peer) -> Option<ChatKind> {
    match peer {
        Peer::User(_) => Some(ChatKind::Person),
        Peer::Group(group) => {
            let is_old =
                matches!(&group.raw, tl::enums::Chat::Chat(chat) if chat.migrated_to.is_some());
            (!is_old).then_some(ChatKind::Group)
        }
        _ => None,
    }
}

fn muted_until(settings: &tl::enums::PeerNotifySettings) -> Option<i64> {
    let tl::enums::PeerNotifySettings::Settings(settings) = settings;
    settings.mute_until.map(i64::from)
}

const UNKNOWN: &str = "Something that the editor does not show";

fn content_of(media: Option<&tl::enums::MessageMedia>) -> Content {
    use tl::enums::MessageMedia as Media;
    let other = |name: &str| Content::Other(name.into());
    match media {
        None | Some(Media::Empty | Media::WebPage(_)) => Content::Text,
        Some(Media::Photo(_)) => Content::Picture,
        Some(Media::Document(media)) => match &media.document {
            Some(tl::enums::Document::Document(document)) => content_of_file(document),
            _ => other("A file that is gone"),
        },
        Some(Media::Contact(_)) => other("Contact"),
        Some(Media::Poll(_)) => other("Poll"),
        Some(Media::Geo(_) | Media::GeoLive(_) | Media::Venue(_)) => other("Place"),
        Some(Media::Dice(dice)) => Content::Other(format!("{} {}", dice.emoticon, dice.value)),
        Some(_) => other(UNKNOWN),
    }
}

/// Stickers, voice messages and videos are files with something more.
fn content_of_file(document: &tl::types::Document) -> Content {
    use tl::enums::DocumentAttribute as Attribute;
    let special = document.attributes.iter().find_map(|attribute| match attribute {
        Attribute::Sticker(sticker) => {
            Some(Content::Other(format!("Sticker {}", sticker.alt).trim_end().into()))
        }
        Attribute::Audio(audio) if audio.voice => {
            Some(Content::Voice { seconds: audio.duration.try_into().unwrap_or(0) })
        }
        Attribute::Animated => Some(Content::Other("Animation".into())),
        _ => None,
    });
    let video = document.attributes.iter().find_map(|attribute| match attribute {
        Attribute::Video(video) if video.round_message => Some("Video message"),
        Attribute::Video(_) => Some("Video"),
        _ => None,
    });
    let name = document.attributes.iter().find_map(|attribute| match attribute {
        Attribute::Filename(name) => Some(name.file_name.clone()),
        _ => None,
    });
    special
        .or_else(|| video.map(|video| Content::Other(video.into())))
        .unwrap_or_else(|| Content::File { name: name.unwrap_or_else(|| "without a name".into()) })
}

/// What happened in a chat, to be read after the name of a person.
fn words_of(action: &tl::enums::MessageAction) -> String {
    use tl::enums::MessageAction as Action;
    match action {
        Action::ChatCreate(chat) => format!("made the group {}", chat.title),
        Action::ChannelCreate(chat) => format!("made the group {}", chat.title),
        Action::ChatEditTitle(chat) => format!("named the group {}", chat.title),
        Action::ChatEditPhoto(_) => "changed the picture of the group".into(),
        Action::ChatDeletePhoto => "removed the picture of the group".into(),
        Action::ChatAddUser(_) => "added someone to the group".into(),
        Action::ChatJoinedByLink(_) | Action::ChatJoinedByRequest => "joined the group".into(),
        Action::ChatDeleteUser(_) => "left the group, or someone else did".into(),
        Action::PinMessage => "pinned a message".into(),
        Action::PhoneCall(_) => "called".into(),
        Action::ContactSignUp => "joined Telegram".into(),
        Action::ScreenshotTaken => "took a picture of the screen".into(),
        Action::CustomAction(action) => action.message.clone(),
        _ => "changed something in the chat".into(),
    }
}

fn message_of(message: &RawMessage) -> Option<Message> {
    let (content, text) = match &message.raw {
        tl::enums::Message::Empty(_) => return None,
        tl::enums::Message::Service(service) => (Content::Notice, words_of(&service.action)),
        tl::enums::Message::Message(raw) => {
            let content = match content_of(raw.media.as_ref()) {
                Content::Text if raw.message.is_empty() => Content::Other(UNKNOWN.into()),
                content => content,
            };
            (content, raw.message.clone())
        }
    };
    let sender = message.sender().map_or_default(name_of);
    Some(Message {
        id: MessageId(message.id()),
        sender,
        is_own: message.outgoing(),
        time: message.date().as_second(),
        content,
        text,
    })
}

/// Reads an update that `grammers` has no form of its own for.
fn news_of(update: &tl::enums::Update) -> Option<News> {
    use tl::enums::{NotifyPeer, Update as Raw};
    let count = |unread: i32| unread.try_into().unwrap_or(0);
    let news = match update {
        Raw::ReadHistoryInbox(read) if read.top_msg_id.is_none() => News::Read {
            chat: id_of(read.peer.clone().into()),
            up_to: MessageId(read.max_id),
            unread: count(read.still_unread_count),
        },
        Raw::ReadChannelInbox(read) => News::Read {
            chat: id_of(PeerId::channel(read.channel_id)?),
            up_to: MessageId(read.max_id),
            unread: count(read.still_unread_count),
        },
        Raw::NotifySettings(settings) => {
            let whom = match &settings.peer {
                NotifyPeer::Peer(peer) => Whom::Chat(id_of(peer.peer.clone().into())),
                NotifyPeer::NotifyUsers => Whom::People,
                NotifyPeer::NotifyChats => Whom::Groups,
                _ => return None,
            };
            News::Muted { whom, until: muted_until(&settings.notify_settings) }
        }
        _ => return None,
    };
    Some(news)
}

impl Connection {
    /// Explains an error, also when the part of `grammers` that has the connection is gone.
    fn explain(&self, error: &InvocationError) -> Failure {
        if self.runner.is_finished() {
            return Failure::Broken("The connection to Telegram has ended with an error".into());
        }
        failure(error)
    }

    async fn invoke<R: tl::RemoteCall>(&self, request: &R) -> Result<R::Return, Failure> {
        self.client.invoke(request).await.map_err(|error| self.explain(&error))
    }

    fn step(&self, result: Result<impl Sized, SignInError>) -> Result<Step, Failure> {
        match result {
            Ok(_) => Ok(Step::Done),
            Err(SignInError::PasswordRequired(token)) => {
                let hint = token.hint().map(str::to_owned);
                *self.password.borrow_mut() = Some(token);
                Ok(Step::Password { hint })
            }
            Err(SignInError::InvalidPassword(token)) => {
                *self.password.borrow_mut() = Some(token);
                Ok(Step::Wrong)
            }
            Err(SignInError::InvalidCode) => Ok(Step::Wrong),
            Err(SignInError::SignUpRequired) => {
                Err(Failure::Refused("This phone number has no account at Telegram".into()))
            }
            Err(SignInError::Other(error)) => Err(self.explain(&error)),
        }
    }

    /// Starts the updates with the state of now. This comes before the first list, so that nothing
    /// is lost between the two.
    async fn follow(&self) -> Result<(), Failure> {
        let mut stream = self.stream.lock().await;
        if stream.is_some() {
            return Ok(());
        }
        let tl::enums::updates::State::State(state) =
            self.invoke(&tl::functions::updates::GetState {}).await?;
        let tl::types::updates::State { pts, qts, date, seq, .. } = state;
        let state = UpdatesState { pts, qts, date, seq, channels: Vec::new() };
        let broken = || Failure::Broken("The session is damaged".into());
        let set = self.session.set_update_state(UpdateState::All(state)).await;
        set.map_err(|_| broken())?;
        let updates = self.updates.borrow_mut().take().ok_or_else(broken)?;
        let configuration = UpdatesConfiguration { catch_up: true };
        let started = self.client.stream_updates(updates, configuration).await;
        *stream = Some(started.map_err(|_| broken())?);
        Ok(())
    }

    /// The settings for all people and all groups. Later changes come as news.
    async fn defaults(&self) -> Result<Muted, Failure> {
        if let Some(muted) = self.muted.get() {
            return Ok(muted);
        }
        let ask = async |peer| {
            let settings = self.invoke(&tl::functions::account::GetNotifySettings { peer }).await?;
            Ok::<_, Failure>(muted_until(&settings).unwrap_or(0))
        };
        let people = ask(tl::enums::InputNotifyPeer::InputNotifyUsers).await?;
        let groups = ask(tl::enums::InputNotifyPeer::InputNotifyChats).await?;
        let muted = Muted { people, groups };
        self.muted.set(Some(muted));
        Ok(muted)
    }

    async fn dialog(&self, dialog: &RawDialog) -> Option<Dialog> {
        let tl::enums::Dialog::Dialog(raw) = &dialog.raw else { return None };
        let peer = dialog.peer();
        let kind = kind_of(peer)?;
        let id = id_of(peer.id());
        let found = peer.to_ref().await.ok()??;
        self.peers.borrow_mut().insert(id, found);
        let name = match peer {
            Peer::User(user) if user.is_self() => "Saved Messages".into(),
            peer => name_of(peer),
        };
        Some(Dialog {
            id,
            name,
            kind,
            unread: raw.unread_count.try_into().unwrap_or(0),
            read_up_to: MessageId(raw.read_inbox_max_id),
            muted_until: muted_until(&raw.notify_settings),
            is_pinned: raw.pinned,
            is_archived: raw.folder_id == Some(1),
            has_own_numbers: peer.id().kind() == PeerKind::Channel,
            last: dialog.last_message.as_ref().and_then(message_of),
        })
    }

    fn peer(&self, chat: ChatId) -> Result<PeerRef, Failure> {
        let peer = self.peers.borrow().get(&chat).copied();
        peer.ok_or_else(|| Failure::Refused("Telegram does not know this chat".into()))
    }

    /// The news in an update, if the editor shows its chat.
    fn read(&self, update: Update) -> Option<News> {
        let chat = |message: &RawMessage| {
            let is_shown = message.peer().is_none_or(|peer| kind_of(peer).is_some());
            is_shown.then(|| id_of(message.peer_id()))
        };
        match update {
            Update::NewMessage(message) => {
                // An empty message has no chat, and `grammers` stops when it is asked for one.
                let new = message_of(&message)?;
                Some(News::Message { chat: chat(&message)?, message: new })
            }
            Update::MessageEdited(message) => {
                let new = message_of(&message)?;
                Some(News::Edited { chat: chat(&message)?, message: new })
            }
            Update::MessageDeleted(deletion) => {
                let channel = deletion.channel_id().map(PeerId::channel);
                let messages = deletion.messages().iter().copied().map(MessageId).collect();
                Some(News::Deleted { chat: channel.flatten().map(id_of), messages })
            }
            Update::Raw(raw) => {
                let news = news_of(&raw.raw)?;
                if let News::Muted { whom: Whom::People | Whom::Groups, .. } = news {
                    self.muted.set(None);
                }
                Some(news)
            }
            _ => None,
        }
    }
}

impl Telegram for Connection {
    fn session(&self) -> Session {
        encode(&self.session)
    }

    async fn is_signed_in(&self) -> Result<bool, Failure> {
        self.client.is_authorized().await.map_err(|error| self.explain(&error))
    }

    async fn ask_for_code(&self, phone: &str) -> Result<(), Failure> {
        let token = self.client.request_login_code(phone, &self.api_hash).await;
        *self.login.borrow_mut() = Some(token.map_err(|error| self.explain(&error))?);
        Ok(())
    }

    async fn enter_code(&self, code: &str) -> Result<Step, Failure> {
        let missing = || Failure::Broken("There was no question for a code".into());
        let token = self.login.borrow_mut().take().ok_or_else(missing)?;
        let result = self.client.sign_in(&token, code).await;
        *self.login.borrow_mut() = Some(token);
        self.step(result)
    }

    async fn enter_password(&self, password: &str) -> Result<Step, Failure> {
        let missing = || Failure::Broken("There was no question for a password".into());
        let token = self.password.borrow_mut().take().ok_or_else(missing)?;
        let result = self.client.check_password(token, password).await;
        self.step(result)
    }

    async fn sign_out(&self) -> Result<(), Failure> {
        self.invoke(&tl::functions::auth::LogOut {}).await.map(drop)
    }

    async fn list(&self) -> Result<Listing, Failure> {
        self.follow().await?;
        let muted = self.defaults().await?;
        let mut dialogs = Vec::new();
        let mut all = self.client.iter_dialogs();
        while let Some(dialog) = all.next().await.map_err(|error| self.explain(&error))? {
            dialogs.extend(self.dialog(&dialog).await);
        }
        Ok(Listing { dialogs, muted })
    }

    async fn messages(
        &self,
        chat: ChatId,
        before: Option<MessageId>,
        count: usize,
    ) -> Result<Vec<Message>, Failure> {
        let mut all = self.client.iter_messages(self.peer(chat)?).limit(count);
        if let Some(before) = before {
            all = all.offset_id(before.0);
        }
        let mut messages = Vec::new();
        while let Some(message) = all.next().await.map_err(|error| self.explain(&error))? {
            messages.extend(message_of(&message));
        }
        messages.reverse();
        Ok(messages)
    }

    async fn send(&self, chat: ChatId, text: &str) -> Result<Option<Message>, Failure> {
        let message = InputMessage::new().text(text);
        match Box::pin(self.client.send_message(self.peer(chat)?, message)).await {
            Ok(message) => Ok(message_of(&message)),
            // The first try has arrived, and only its answer was lost.
            Err(error) if error.is("RANDOM_ID_DUPLICATE") => Ok(None),
            Err(error) => Err(self.explain(&error)),
        }
    }

    async fn mark_read(&self, chat: ChatId, up_to: MessageId) -> Result<(), Failure> {
        let peer = self.peer(chat)?;
        let max_id = up_to.0;
        if peer.id.kind() == PeerKind::Channel {
            let channel = peer.into();
            self.invoke(&tl::functions::channels::ReadHistory { channel, max_id }).await.map(drop)
        } else {
            let peer = peer.into();
            self.invoke(&tl::functions::messages::ReadHistory { peer, max_id }).await.map(drop)
        }
    }

    async fn news(&self) -> Result<News, Failure> {
        let mut stream = self.stream.lock().await;
        let missing = || Failure::Broken("The updates have not started".into());
        let stream = stream.as_mut().ok_or_else(missing)?;
        loop {
            let update = stream.next().await.map_err(|error| self.explain(&error))?;
            if let Some(news) = self.read(update) {
                return Ok(news);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use grammers_client::tl::enums::{DocumentAttribute, MessageMedia};
    use grammers_client::tl::types as raw;

    use super::*;

    #[test]
    fn a_session_comes_back_from_its_bytes() {
        let mut data = SessionData { home_dc: 4, ..SessionData::default() };
        for (id, option) in &mut data.dc_options {
            option.auth_key = (id % 2 == 0).then_some([u8::try_from(*id).unwrap(); 256]);
        }
        let options = data.dc_options.clone();
        let bytes = encode(&MemorySession::from(data));
        let back = decode(&bytes).unwrap();
        assert_eq!(back.home_dc, 4);
        for (id, option) in options.into_iter().filter(|(id, _)| id % 2 == 0) {
            let new = &back.dc_options[&id];
            assert_eq!(
                (new.ipv4, new.ipv6, new.auth_key),
                (option.ipv4, option.ipv6, option.auth_key)
            );
        }
    }

    #[test]
    fn a_session_without_the_key_of_its_home_is_none() {
        let data = SessionData { home_dc: 2, ..SessionData::default() };
        assert!(decode(&encode(&MemorySession::from(data))).is_none());
        assert!(decode(&Session(vec![1, 2, 3])).is_none());
    }

    fn rpc(code: i32, name: &str, value: Option<u32>) -> InvocationError {
        InvocationError::Rpc(RpcError { code, name: name.into(), value, caused_by: None })
    }

    #[test]
    fn an_error_of_telegram_says_what_to_do() {
        let signed_out = [(401, "AUTH_KEY_UNREGISTERED"), (406, "AUTH_KEY_DUPLICATED")];
        for (code, name) in signed_out {
            assert_eq!(failure(&rpc(code, name, None)), Failure::SignedOut, "{name}");
        }
        let unknown = |status| InvocationError::Transport(TransportError::BadStatus { status });
        assert_eq!(failure(&unknown(404)), Failure::SignedOut);
        assert!(matches!(failure(&unknown(429)), Failure::Offline(_)));
        let refused = |text: &str| Failure::Refused(text.into());
        assert_eq!(
            failure(&rpc(420, "FLOOD_WAIT", Some(31))),
            refused("Telegram wants a pause of 31 seconds")
        );
        assert_eq!(
            failure(&rpc(400, "NEW_ERROR", None)),
            refused("Telegram refuses this with NEW_ERROR")
        );
        for error in [rpc(500, "INTERNAL", None), InvocationError::Dropped("the runner has gone")] {
            assert!(matches!(failure(&error), Failure::Offline(_)), "{error}");
        }
    }

    fn file(attributes: Vec<DocumentAttribute>) -> MessageMedia {
        let document = raw::Document {
            id: 1,
            access_hash: 1,
            file_reference: Vec::new(),
            date: 0,
            mime_type: String::new(),
            size: 1,
            thumbs: None,
            video_thumbs: None,
            dc_id: 1,
            attributes,
        };
        MessageMedia::Document(raw::MessageMediaDocument {
            document: Some(document.into()),
            ..gone()
        })
    }

    fn gone() -> raw::MessageMediaDocument {
        raw::MessageMediaDocument {
            nopremium: false,
            spoiler: false,
            video: false,
            round: false,
            voice: false,
            document: None,
            alt_documents: None,
            video_cover: None,
            video_timestamp: None,
            ttl_seconds: Some(1),
        }
    }

    #[test]
    fn a_file_says_what_it_is() {
        let name = || raw::DocumentAttributeFilename { file_name: "plan.pdf".into() }.into();
        let sound = |voice| {
            let duration = 7;
            let (title, performer, waveform) = (None, None, None);
            raw::DocumentAttributeAudio { voice, duration, title, performer, waveform }.into()
        };
        let other = |name: &str| Content::Other(name.into());
        let cases = [
            (file(vec![name()]), Content::File { name: "plan.pdf".into() }),
            (file(vec![]), Content::File { name: "without a name".into() }),
            (file(vec![sound(true)]), Content::Voice { seconds: 7 }),
            (file(vec![sound(false), name()]), Content::File { name: "plan.pdf".into() }),
            (file(vec![name(), DocumentAttribute::Animated]), other("Animation")),
            (gone().into(), other("A file that is gone")),
            (MessageMedia::Unsupported, other(UNKNOWN)),
            (MessageMedia::Empty, Content::Text),
        ];
        for (media, content) in cases {
            assert_eq!(content_of(Some(&media)), content);
        }
    }

    #[test]
    fn telegram_tells_what_was_read_and_muted_on_another_device() {
        let user = || raw::PeerUser { user_id: 7 }.into();
        let read = |top_msg_id| {
            let (folder_id, peer, max_id, still_unread_count) = (None, user(), 12, 3);
            let (pts, pts_count) = (1, 1);
            raw::UpdateReadHistoryInbox {
                folder_id,
                peer,
                top_msg_id,
                max_id,
                still_unread_count,
                pts,
                pts_count,
            }
            .into()
        };
        let news = News::Read { chat: ChatId(7), up_to: MessageId(12), unread: 3 };
        assert_eq!(news_of(&read(None)), Some(news));
        assert_eq!(news_of(&read(Some(5))), None, "it is only one topic of a group");

        let settings = raw::PeerNotifySettings {
            show_previews: None,
            silent: None,
            mute_until: Some(i32::MAX),
            ios_sound: None,
            android_sound: None,
            other_sound: None,
            stories_muted: None,
            stories_hide_sender: None,
            stories_ios_sound: None,
            stories_android_sound: None,
            stories_other_sound: None,
        };
        let muted = |peer| {
            let notify_settings = settings.clone().into();
            news_of(&raw::UpdateNotifySettings { peer, notify_settings }.into())
        };
        let until = Some(i64::from(i32::MAX));
        let one = raw::NotifyPeer { peer: user() }.into();
        assert_eq!(muted(one), Some(News::Muted { whom: Whom::Chat(ChatId(7)), until }));
        let groups = tl::enums::NotifyPeer::NotifyChats;
        assert_eq!(muted(groups), Some(News::Muted { whom: Whom::Groups, until }));
        assert_eq!(muted(tl::enums::NotifyPeer::NotifyBroadcasts), None);
    }
}
