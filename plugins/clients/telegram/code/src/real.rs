//! The implementation of the interface with the library `grammers`.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::fmt;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddrV4, SocketAddrV6};
use std::sync::Arc;
use std::time::Duration;

use grammers_client::client::{DownloadIter, LoginToken, PasswordToken, UpdateStream};
use grammers_client::media::{InputAudio, Media as RawMedia, PhotoSize, Uploaded};
use grammers_client::message::{InputMessage, InputReactions, Message as RawMessage};
use grammers_client::peer::{Dialog as RawDialog, Peer};
use grammers_client::sender::{AutoSleep, ConnectionParams, RpcError, UpdatesConfiguration};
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
use tokio::sync::Mutex;
use tokio::sync::mpsc::Receiver;
use tokio::task::JoinHandle;

use crate::messages::{ChatId, ChatKind, Content, FileKind, MessageId, Original};
use crate::picture;
use crate::secrets::{Identity, Session};
use crate::telegram::{
    Attachment, Connect, Dialog, Download, Failure, Listing, Media, Message, Muted, News, Page,
    Part, Reaction, Source, Step, Telegram, Whom,
};

/// The highest number of a data center in a session.
const LAST_CENTER: i32 = 20;
/// The longest pause that a request makes by itself if Telegram requires one. The user sees the
/// message about a longer one.
const PAUSE: Duration = Duration::from_secs(5);

/// Connects to the servers of Telegram.
#[derive(Clone, Copy, Debug, Default)]
pub struct Grammers;

/// The stored form of a session, with the home data center of the user and the key for each one.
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
    /// The channel of the updates, until the first list starts their stream.
    updates: RefCell<Option<Receiver<UpdatesLike>>>,
    stream: Mutex<Option<UpdateStream>>,
    /// The reference to each chat of the list, which requests need.
    peers: RefCell<HashMap<ChatId, PeerRef>>,
    /// The settings for all people and all groups, after they are loaded.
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
        // Telegram lists these values under the devices of the user.
        let parameters = ConnectionParams {
            device_model: "text-editor".into(),
            app_version: env!("CARGO_PKG_VERSION").into(),
            retry_policy: Box::new(AutoSleep { threshold: PAUSE, ..AutoSleep::default() }),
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

/// Returns the message for an error that Telegram returned.
fn refusal(error: &RpcError) -> String {
    let pause = error.value.unwrap_or_default();
    match error.name.as_str() {
        "FLOOD_WAIT" | "FLOOD_PREMIUM_WAIT" => {
            format!("Telegram requires a pause of {pause} seconds")
        }
        "SLOWMODE_WAIT" => format!("This group allows the next message in {pause} seconds"),
        "PEER_FLOOD" => "Telegram has limited this account for some time".into(),
        "CHAT_WRITE_FORBIDDEN" | "CHAT_SEND_PLAIN_FORBIDDEN" | "CHAT_RESTRICTED" => {
            "You cannot write in this chat".into()
        }
        "REPLY_MESSAGE_ID_INVALID" | "MESSAGE_ID_INVALID" => "The message was deleted".into(),
        "MESSAGE_EDIT_TIME_EXPIRED" => "This message is too old to change".into(),
        "MESSAGE_DELETE_FORBIDDEN" => "Telegram does not allow to delete this message".into(),
        "REACTION_INVALID" => "This chat does not allow this reaction".into(),
        "REACTIONS_TOO_MANY" => "This message already has too many different reactions".into(),
        "USER_IS_BLOCKED" | "YOU_BLOCKED_USER" => "One of you has blocked the other".into(),
        "INPUT_USER_DEACTIVATED" => "This account was deleted".into(),
        "CHANNEL_PRIVATE" | "CHAT_FORBIDDEN" => "You are no longer in this group".into(),
        "API_ID_INVALID" => "The `api_id` does not match the `api_hash`".into(),
        "PHONE_NUMBER_INVALID" => "This phone number is not valid".into(),
        "PHONE_NUMBER_BANNED" => "Telegram has locked this phone number".into(),
        "PHONE_CODE_EXPIRED" => "The code has expired".into(),
        "FILE_PARTS_INVALID" | "FILE_PART_TOO_BIG" => "The file is too large for Telegram".into(),
        "IMAGE_PROCESS_FAILED"
        | "PHOTO_EXT_INVALID"
        | "PHOTO_INVALID"
        | "PHOTO_INVALID_DIMENSIONS"
        | "PHOTO_SAVE_FILE_INVALID" => {
            "Telegram does not accept this file as a picture. Send it as a file".into()
        }
        "CHAT_SEND_PHOTOS_FORBIDDEN" => "This group does not allow pictures".into(),
        "CHAT_SEND_DOCS_FORBIDDEN" | "CHAT_SEND_MEDIA_FORBIDDEN" => {
            "This group does not allow files".into()
        }
        "CHAT_SEND_VOICES_FORBIDDEN" => "This group does not allow voice messages".into(),
        "VOICE_MESSAGES_FORBIDDEN" => "This person does not accept voice messages".into(),
        name => format!("Telegram returned the error {name}"),
    }
}

/// Whether the session has ended.
fn is_over(error: &RpcError) -> bool {
    error.code == 401 || error.name == "AUTH_KEY_DUPLICATED"
}

fn failure(error: &InvocationError) -> Failure {
    match error {
        InvocationError::Rpc(error) if is_over(error) => Failure::SignedOut,
        // The key of the session is not valid.
        InvocationError::Transport(TransportError::BadStatus { status: 404 }) => Failure::SignedOut,
        // This is an error of the server.
        InvocationError::Rpc(error) if error.code >= 500 || error.code < 0 => {
            Failure::Offline(format!("Telegram returned the error {}", error.name))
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

/// Returns the kind of a person or a group, and `None` for a channel or a community.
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

const UNKNOWN: &str = "Unsupported message";

fn content_of(media: Option<&tl::enums::MessageMedia>) -> Content {
    use tl::enums::MessageMedia as Media;
    let other = |name: &str| Content::Other(name.into());
    match media {
        None | Some(Media::Empty | Media::WebPage(_)) => Content::Text,
        Some(Media::Photo(media)) => match &media.photo {
            Some(tl::enums::Photo::Photo(_)) if media.ttl_seconds.is_some() => {
                other("Self-destructing picture")
            }
            Some(tl::enums::Photo::Photo(photo)) => {
                let sizes = photo.sizes.iter().filter_map(size_of);
                let size = sizes.max_by_key(|[width, height]| width * height);
                Content::Picture { size: size.unwrap_or_default() }
            }
            _ => other("Expired picture"),
        },
        Some(Media::Document(media)) => match &media.document {
            Some(tl::enums::Document::Document(_)) if media.ttl_seconds.is_some() => {
                other("Self-destructing file")
            }
            Some(tl::enums::Document::Document(document)) => content_of_file(document),
            _ => other("Expired file"),
        },
        Some(Media::Contact(_)) => other("Contact"),
        Some(Media::Poll(_)) => other("Poll"),
        Some(Media::Geo(_) | Media::GeoLive(_) | Media::Venue(_)) => other("Place"),
        Some(Media::Dice(dice)) => Content::Other(format!("{} {}", dice.emoticon, dice.value)),
        Some(_) => other(UNKNOWN),
    }
}

/// Returns the width and the height of a version of a picture, or `None` for a preview.
fn size_of(size: &tl::enums::PhotoSize) -> Option<[u32; 2]> {
    use tl::enums::PhotoSize as Size;
    let [width, height] = match size {
        Size::Size(size) => [size.w, size.h],
        Size::Progressive(size) => [size.w, size.h],
        Size::PhotoCachedSize(size) => [size.w, size.h],
        _ => return None,
    };
    Some([width.try_into().ok()?, height.try_into().ok()?])
}

/// Returns the content of a file. Stickers, voice messages and videos are files with an attribute.
fn content_of_file(document: &tl::types::Document) -> Content {
    use tl::enums::DocumentAttribute as Attribute;
    let special = document.attributes.iter().find_map(|attribute| match attribute {
        Attribute::Sticker(sticker) => {
            Some(Content::Other(format!("Sticker {}", sticker.alt).trim_end().into()))
        }
        Attribute::Audio(audio) if audio.voice => {
            Some(Content::Voice { seconds: audio.duration.try_into().unwrap_or(0) })
        }
        _ => None,
    });
    let kind = document.attributes.iter().filter_map(|attribute| match attribute {
        Attribute::Animated => Some(FileKind::Animation),
        Attribute::Video(video) if video.round_message => Some(FileKind::VideoMessage),
        Attribute::Video(_) => Some(FileKind::Video),
        Attribute::Audio(_) => Some(FileKind::Sound),
        _ => None,
    });
    // An animation is also a video.
    let kind = kind.max_by_key(|kind| *kind == FileKind::Animation);
    special.unwrap_or_else(|| Content::File {
        kind: kind.unwrap_or(FileKind::Plain),
        name: name_of_file(document),
        size: document.size.try_into().unwrap_or(0),
    })
}

fn name_of_file(document: &tl::types::Document) -> String {
    let name = document.attributes.iter().find_map(|attribute| match attribute {
        tl::enums::DocumentAttribute::Filename(name) => Some(name.file_name.clone()),
        _ => None,
    });
    name.unwrap_or_default()
}

/// Selects the version of a picture for a download, and returns it with its size.
fn version(versions: Vec<PhotoSize>, part: Part) -> Option<(PhotoSize, u64)> {
    let versions = versions.into_iter().filter_map(|version| {
        let size = match &version {
            PhotoSize::Size(size) => [size.width, size.height],
            PhotoSize::Progressive(size) => [size.width, size.height],
            PhotoSize::Cached(size) => [size.width, size.height],
            _ => return None,
        };
        Some((size.map(|pixels| pixels.try_into().unwrap_or(0)), version))
    });
    let (sizes, mut versions): (Vec<_>, Vec<_>) = versions.unzip();
    let most = if let Part::Picture(most) = part { most } else { [u32::MAX; 2] };
    let version = versions.swap_remove(picture::choose(&sizes, most)?);
    let size = version.size() as u64;
    Some((version, size))
}

/// Returns the error of an upload. The error of a request is inside the one of the stream.
fn upload_failure(error: std::io::Error) -> Result<InvocationError, Failure> {
    let reading = |error| Failure::Refused(format!("The file cannot be read: {error}"));
    if error.get_ref().is_none_or(|inner| !inner.is::<InvocationError>()) {
        return Err(reading(error));
    }
    error.downcast::<InvocationError>().map_err(reading)
}

/// An attachment during its download from Telegram.
pub struct Transfer {
    parts: DownloadIter,
    attachment: Attachment,
}

impl fmt::Debug for Transfer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Transfer").field("attachment", &self.attachment).finish_non_exhaustive()
    }
}

impl Download for Transfer {
    fn attachment(&self) -> &Attachment {
        &self.attachment
    }

    async fn next(&mut self) -> Result<Option<Vec<u8>>, Failure> {
        self.parts.next().await.map_err(|error| failure(&error))
    }
}

/// Returns the description of an event in a chat, which follows the name of a person.
fn words_of(action: &tl::enums::MessageAction) -> String {
    use tl::enums::MessageAction as Action;
    match action {
        Action::ChatCreate(chat) => format!("created the group {}", chat.title),
        Action::ChannelCreate(chat) => format!("created the group {}", chat.title),
        Action::ChatEditTitle(chat) => format!("renamed the group to {}", chat.title),
        Action::ChatEditPhoto(_) => "changed the picture of the group".into(),
        Action::ChatDeletePhoto => "removed the picture of the group".into(),
        Action::ChatAddUser(_) => "added someone to the group".into(),
        Action::ChatJoinedByLink(_) | Action::ChatJoinedByRequest => "joined the group".into(),
        Action::ChatDeleteUser(_) => "removed someone from the group, or left it".into(),
        Action::PinMessage => "pinned a message".into(),
        Action::PhoneCall(_) => "called".into(),
        Action::ContactSignUp => "joined Telegram".into(),
        Action::ScreenshotTaken => "took a screenshot".into(),
        Action::CustomAction(action) => action.message.clone(),
        _ => "changed the chat".into(),
    }
}

/// Returns the original of a reply in the same chat.
fn original_of(header: tl::enums::MessageReplyHeader) -> Option<Original> {
    let tl::enums::MessageReplyHeader::Header(header) = header else { return None };
    // In a group with topics, each message names its topic like an original.
    let is_topic = header.forum_topic && header.reply_to_top_id.is_none();
    if is_topic || header.reply_to_peer_id.is_some() {
        return None;
    }
    let quote = header.quote_text.filter(|_| header.quote).unwrap_or_default();
    Some(Original { id: MessageId(header.reply_to_msg_id?), quote })
}

fn reactions_of(reactions: &tl::enums::MessageReactions) -> Vec<Reaction> {
    let tl::enums::MessageReactions::Reactions(reactions) = reactions;
    let reaction = |count: &tl::enums::ReactionCount| {
        let tl::enums::ReactionCount::Count(count) = count;
        let emoji = match &count.reaction {
            tl::enums::Reaction::Emoji(emoji) => emoji.emoticon.clone(),
            tl::enums::Reaction::CustomEmoji(_) => "[emoji]".into(),
            tl::enums::Reaction::Paid => "\u{2b50}".into(),
            tl::enums::Reaction::Empty => return None,
        };
        let is_own = (!reactions.min).then_some(count.chosen_order.is_some());
        Some(Reaction { emoji, count: count.count.try_into().unwrap_or(0), is_own })
    };
    reactions.results.iter().filter_map(reaction).collect()
}

fn message_of(message: &RawMessage) -> Option<Message> {
    let (mut is_edited, mut reactions) = (false, Vec::new());
    let (content, text) = match &message.raw {
        tl::enums::Message::Empty(_) => return None,
        tl::enums::Message::Service(service) => (Content::Notice, words_of(&service.action)),
        tl::enums::Message::Message(raw) => {
            let content = match content_of(raw.media.as_ref()) {
                Content::Text if raw.message.is_empty() => Content::Other(UNKNOWN.into()),
                content => content,
            };
            is_edited = raw.edit_date.is_some() && !raw.edit_hide;
            reactions = raw.reactions.as_ref().map_or_default(reactions_of);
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
        original: message.reply_header().and_then(original_of),
        is_edited,
        reactions,
    })
}

/// Converts an update that `grammers` returns in its raw form.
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
        Raw::MessageReactions(update) => News::Reactions {
            chat: id_of(update.peer.clone().into()),
            message: MessageId(update.msg_id),
            reactions: reactions_of(&update.reactions),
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
    /// Converts an error. If the connection task of `grammers` has ended, a new request cannot work.
    fn explain(&self, error: &InvocationError) -> Failure {
        if self.runner.is_finished() {
            return Failure::Broken("The connection to Telegram stopped with an error".into());
        }
        failure(error)
    }

    async fn invoke<R: tl::RemoteCall>(&self, request: &R) -> Result<R::Return, Failure> {
        self.client.invoke(request).await.map_err(|error| self.explain(&error))
    }

    async fn deliver(
        &self,
        chat: ChatId,
        message: InputMessage,
    ) -> Result<Option<Message>, Failure> {
        match Box::pin(self.client.send_message(self.peer(chat)?, message)).await {
            Ok(message) => Ok(message_of(&message)),
            // The first attempt succeeded, and only its response was lost.
            Err(error) if error.is("RANDOM_ID_DUPLICATE") => Ok(None),
            Err(error) => Err(self.explain(&error)),
        }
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
                Err(Failure::Refused("This phone number does not have a Telegram account".into()))
            }
            Err(SignInError::Other(error)) => Err(self.explain(&error)),
        }
    }

    /// Starts the updates from the current state. This happens before the first list is loaded, so
    /// that no update is lost between the two.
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

    /// Returns the settings for all people and all groups. Later changes follow as updates.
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
        peer.ok_or_else(|| Failure::Refused("This chat is not in the list".into()))
    }

    /// Converts an update, or returns `None` if the editor does not show its chat.
    fn read(&self, update: Update) -> Option<News> {
        let chat = |message: &RawMessage| {
            let is_shown = message.peer().is_none_or(|peer| kind_of(peer).is_some());
            is_shown.then(|| id_of(message.peer_id()))
        };
        match update {
            Update::NewMessage(message) => {
                // An empty message is without a chat, and `grammers` panics on a request for it.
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
    type Download = Transfer;
    type Uploaded = Uploaded;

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
        let missing = || Failure::Broken("No code was requested".into());
        let token = self.login.borrow_mut().take().ok_or_else(missing)?;
        let result = self.client.sign_in(&token, code).await;
        *self.login.borrow_mut() = Some(token);
        self.step(result)
    }

    async fn enter_password(&self, password: &str) -> Result<Step, Failure> {
        let missing = || Failure::Broken("No password was requested".into());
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
    ) -> Result<Page, Failure> {
        let mut all = self.client.iter_messages(self.peer(chat)?).limit(count);
        if let Some(before) = before {
            all = all.offset_id(before.0);
        }
        let (mut messages, mut received) = (Vec::new(), 0);
        while let Some(message) = all.next().await.map_err(|error| self.explain(&error))? {
            // A deleted message can be in the response, but it is not shown.
            received += 1;
            messages.extend(message_of(&message));
        }
        messages.reverse();
        Ok(Page { messages, is_start: received < count })
    }

    async fn find(&self, chat: ChatId, messages: &[MessageId]) -> Result<Vec<Message>, Failure> {
        let messages: Vec<_> = messages.iter().map(|message| message.0).collect();
        let found = self.client.get_messages_by_id(self.peer(chat)?, &messages).await;
        let found = found.map_err(|error| self.explain(&error))?;
        Ok(found.iter().flatten().filter_map(message_of).collect())
    }

    async fn send(
        &self,
        chat: ChatId,
        text: &str,
        original: Option<MessageId>,
    ) -> Result<Option<Message>, Failure> {
        let original = original.map(|original| original.0);
        self.deliver(chat, InputMessage::new().text(text).reply_to(original)).await
    }

    async fn edit(&self, chat: ChatId, message: MessageId, text: &str) -> Result<(), Failure> {
        let new = InputMessage::new().text(text);
        match Box::pin(self.client.edit_message(self.peer(chat)?, message.0, new)).await {
            Err(error) if !error.is("MESSAGE_NOT_MODIFIED") => Err(self.explain(&error)),
            _ => Ok(()),
        }
    }

    async fn delete(&self, chat: ChatId, message: MessageId) -> Result<(), Failure> {
        let result = self.client.delete_messages(self.peer(chat)?, &[message.0]).await;
        result.map(drop).map_err(|error| self.explain(&error))
    }

    async fn react(
        &self,
        chat: ChatId,
        message: MessageId,
        emoji: Option<&str>,
    ) -> Result<(), Failure> {
        let reaction = emoji.map_or_else(InputReactions::remove, InputReactions::emoticon);
        let result = self.client.send_reactions(self.peer(chat)?, message.0, reaction).await;
        result.map_err(|error| self.explain(&error))
    }

    async fn reactions(
        &self,
        chat: ChatId,
        messages: &[MessageId],
    ) -> Result<Vec<(MessageId, Vec<Reaction>)>, Failure> {
        let id = messages.iter().map(|message| message.0).collect();
        let peer = self.peer(chat)?.into();
        let request = tl::functions::messages::GetMessagesReactions { peer, id };
        let updates = match self.invoke(&request).await? {
            tl::enums::Updates::Updates(all) => all.updates,
            tl::enums::Updates::Combined(all) => all.updates,
            _ => Vec::new(),
        };
        let found = updates.iter().filter_map(|update| match news_of(update)? {
            News::Reactions { message, reactions, .. } => Some((message, reactions)),
            _ => None,
        });
        Ok(found.collect())
    }

    async fn download(
        &self,
        chat: ChatId,
        message: MessageId,
        part: Part,
    ) -> Result<Transfer, Failure> {
        // A new copy of the message has a valid reference to its file. An old reference expires.
        let messages = self.client.get_messages_by_id(self.peer(chat)?, &[message.0]).await;
        let messages = messages.map_err(|error| self.explain(&error))?;
        let message = messages.into_iter().flatten().next();
        let missing = || Failure::Refused("The message was deleted".into());
        let message = message.ok_or_else(missing)?;
        let time = message.date().as_second();
        let empty = || Failure::Refused("The file is no longer available".into());
        match message.media().ok_or_else(empty)? {
            RawMedia::Photo(photo) => {
                let (version, size) = version(photo.thumbs(), part).ok_or_else(empty)?;
                let (name, media_type) = (String::new(), "image/jpeg".into());
                let attachment = Attachment { name, media_type, size, time };
                Ok(Transfer { parts: self.client.iter_download(&version), attachment })
            }
            RawMedia::Document(document) => {
                let attachment = Attachment {
                    name: document.name().unwrap_or_default().into(),
                    media_type: document.mime_type().unwrap_or_default().into(),
                    size: document.size().ok_or_else(empty)? as u64,
                    time,
                };
                Ok(Transfer { parts: self.client.iter_download(&document), attachment })
            }
            _ => Err(empty()),
        }
    }

    async fn upload(
        &self,
        mut source: Source<'_>,
        name: String,
        size: u64,
    ) -> Result<Uploaded, Failure> {
        let too_large = |_| Failure::Refused("The file is too large for Telegram".into());
        let size = size.try_into().map_err(too_large)?;
        let result = self.client.upload_stream(&mut source, size, name).await;
        result.map_err(|error| match upload_failure(error) {
            Ok(error) => self.explain(&error),
            Err(failure) => failure,
        })
    }

    async fn send_file(
        &self,
        chat: ChatId,
        file: Uploaded,
        media: Media,
        text: &str,
        original: Option<MessageId>,
    ) -> Result<Option<Message>, Failure> {
        let message = InputMessage::new().text(text).reply_to(original.map(|original| original.0));
        let message = match media {
            Media::Picture => message.photo(file),
            Media::File => message.file(file),
            Media::Voice { length, waveform } => message.media(
                InputAudio::new(file)
                    .mime_type("audio/ogg")
                    .voice(true)
                    .duration(length)
                    .waveform(Some(waveform)),
            ),
        };
        self.deliver(chat, message).await
    }

    async fn mark_played(&self, chat: ChatId, message: MessageId) -> Result<(), Failure> {
        let peer = self.peer(chat)?;
        let id = vec![message.0];
        if peer.id.kind() == PeerKind::Channel {
            let request = tl::functions::channels::ReadMessageContents { channel: peer.into(), id };
            self.invoke(&request).await.map(drop)
        } else {
            self.invoke(&tl::functions::messages::ReadMessageContents { id }).await.map(drop)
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
            refused("Telegram requires a pause of 31 seconds")
        );
        assert_eq!(
            failure(&rpc(400, "NEW_ERROR", None)),
            refused("Telegram returned the error NEW_ERROR")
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
            size: 12,
            thumbs: None,
            video_thumbs: None,
            dc_id: 1,
            attributes,
        };
        MessageMedia::Document(raw::MessageMediaDocument {
            document: Some(document.into()),
            ttl_seconds: None,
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
        let video = |round_message| {
            raw::DocumentAttributeVideo {
                round_message,
                supports_streaming: false,
                nosound: false,
                duration: 7.0,
                w: 1,
                h: 1,
                preload_prefix_size: None,
                video_start_ts: None,
                video_codec: None,
            }
            .into()
        };
        let other = |name: &str| Content::Other(name.into());
        let known = |kind, name: &str| Content::File { kind, name: name.into(), size: 12 };
        let animated = DocumentAttribute::Animated;
        let mut timed = file(vec![name()]);
        if let MessageMedia::Document(document) = &mut timed {
            document.ttl_seconds = Some(1);
        }
        let cases = [
            (file(vec![name()]), known(FileKind::Plain, "plan.pdf")),
            (file(vec![]), known(FileKind::Plain, "")),
            (file(vec![sound(true)]), Content::Voice { seconds: 7 }),
            (file(vec![sound(false), name()]), known(FileKind::Sound, "plan.pdf")),
            (file(vec![animated, video(false)]), known(FileKind::Animation, "")),
            (file(vec![video(false)]), known(FileKind::Video, "")),
            (file(vec![video(true)]), known(FileKind::VideoMessage, "")),
            (timed, other("Self-destructing file")),
            (gone().into(), other("Expired file")),
            (MessageMedia::Unsupported, other(UNKNOWN)),
            (MessageMedia::Empty, Content::Text),
        ];
        for (media, content) in cases {
            assert_eq!(content_of(Some(&media)), content);
        }
    }

    fn picture(sizes: Vec<tl::enums::PhotoSize>) -> raw::Photo {
        raw::Photo {
            has_stickers: false,
            id: 1,
            access_hash: 1,
            file_reference: Vec::new(),
            date: 0,
            sizes,
            video_sizes: None,
            dc_id: 1,
        }
    }

    fn versions() -> Vec<tl::enums::PhotoSize> {
        let preview = raw::PhotoStrippedSize { r#type: "i".into(), bytes: vec![1, 2, 3] };
        let small = raw::PhotoSize { r#type: "m".into(), w: 320, h: 240, size: 9 };
        let large = raw::PhotoSizeProgressive {
            r#type: "x".into(),
            w: 800,
            h: 600,
            sizes: vec![20, 90, 70],
        };
        vec![preview.into(), small.into(), large.into()]
    }

    #[test]
    fn a_picture_has_the_size_of_its_largest_version() {
        let media = |photo, ttl_seconds| {
            let (spoiler, live_photo, video) = (false, false, None);
            raw::MessageMediaPhoto { spoiler, live_photo, photo, ttl_seconds, video }.into()
        };
        let photo = || Some(picture(versions()).into());
        let other = |name: &str| Content::Other(name.into());
        for (media, content) in [
            (media(photo(), None), Content::Picture { size: [800, 600] }),
            (media(photo(), Some(5)), other("Self-destructing picture")),
            (media(None, Some(5)), other("Expired picture")),
        ] {
            assert_eq!(content_of(Some(&media)), content);
        }
    }

    #[test]
    fn a_download_has_a_version_without_an_enlargement() {
        let photo = grammers_client::media::Photo::from_raw(picture(versions()).into());
        let choose = |part| {
            version(photo.thumbs(), part).map(|(version, size)| (version.photo_type(), size))
        };
        assert_eq!(choose(Part::Picture([300, 300])), Some(("m".into(), 9)));
        assert_eq!(choose(Part::Picture([400, 400])), Some(("x".into(), 90)));
        assert_eq!(choose(Part::File), Some(("x".into(), 90)));
        assert!(version(Vec::new(), Part::File).is_none());
    }

    #[test]
    fn an_upload_can_fail_at_the_file_or_at_telegram() {
        let lost = std::io::Error::other(rpc(400, "FILE_PARTS_INVALID", None));
        let error = upload_failure(lost).unwrap();
        assert_eq!(failure(&error), Failure::Refused("The file is too large for Telegram".into()));
        let reading = std::io::Error::other("the disk is gone");
        assert_eq!(
            upload_failure(reading).unwrap_err(),
            Failure::Refused("The file cannot be read: the disk is gone".into())
        );
    }

    #[test]
    fn a_reply_names_its_original() {
        let header = |change: fn(&mut raw::MessageReplyHeader)| {
            let mut header = raw::MessageReplyHeader {
                reply_to_scheduled: false,
                forum_topic: false,
                quote: false,
                reply_to_ephemeral: false,
                reply_to_msg_id: Some(7),
                reply_to_peer_id: None,
                reply_from: None,
                reply_media: None,
                reply_to_top_id: None,
                quote_text: None,
                quote_entities: None,
                quote_offset: None,
                todo_item_id: None,
                poll_option: None,
                quote_rich: None,
            };
            change(&mut header);
            original_of(header.into())
        };
        let original = |quote: &str| Some(Original { id: MessageId(7), quote: quote.into() });
        assert_eq!(header(|_| ()), original(""));
        let quoted = header(|header| (header.quote, header.quote_text) = (true, Some("a".into())));
        assert_eq!(quoted, original("a"));
        assert_eq!(header(|header| header.forum_topic = true), None, "it is only the topic");
        let in_topic =
            header(|header| (header.forum_topic, header.reply_to_top_id) = (true, Some(3)));
        assert_eq!(in_topic, original(""));
        let other_chat = header(|header| {
            header.reply_to_peer_id = Some(raw::PeerUser { user_id: 7 }.into());
        });
        assert_eq!(other_chat, None);
    }

    #[test]
    fn an_update_has_all_reactions_to_a_message() {
        let count =
            |reaction, chosen_order| raw::ReactionCount { chosen_order, reaction, count: 2 }.into();
        let news = |min| {
            let emoji = raw::ReactionEmoji { emoticon: "\u{2764}".into() }.into();
            let custom = raw::ReactionCustomEmoji { document_id: 1 }.into();
            let empty = tl::enums::Reaction::Empty;
            let reactions = raw::MessageReactions {
                min,
                can_see_list: false,
                reactions_as_tags: false,
                results: vec![count(emoji, Some(1)), count(custom, None), count(empty, None)],
                recent_reactions: None,
                top_reactors: None,
            }
            .into();
            let (peer, msg_id) = (raw::PeerUser { user_id: 7 }.into(), 12);
            let (top_msg_id, saved_peer_id) = (None, None);
            news_of(
                &raw::UpdateMessageReactions { peer, msg_id, top_msg_id, saved_peer_id, reactions }
                    .into(),
            )
        };
        let wanted = |own: [Option<bool>; 2]| {
            let both = ["\u{2764}", "[emoji]"].into_iter().zip(own);
            let reaction =
                |(emoji, is_own): (&str, _)| Reaction { emoji: emoji.into(), count: 2, is_own };
            let reactions = both.map(reaction).collect();
            Some(News::Reactions { chat: ChatId(7), message: MessageId(12), reactions })
        };
        assert_eq!(news(false), wanted([Some(true), Some(false)]));
        assert_eq!(news(true), wanted([None, None]), "a short update leaves the user out");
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
