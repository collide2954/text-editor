#![allow(dead_code, reason = "each test program uses its own part")]
#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

use std::cell::{Cell, RefCell, RefMut};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::fmt;
use std::future::pending;
use std::rc::Rc;
use std::time::Duration;

use text_editor_interface::{
    Call, Calls, FileId, FromPlugin, Outcome, Problem, RATE, RequestId, ServiceEvent, ToPlugin,
};
use tokio::io::AsyncReadExt as _;
use tokio::select;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::time::{Instant, sleep, sleep_until};
use wasm_plugin_telegram::messages::{ChatId, ChatKind, Content, FileKind, MessageId, Original};
use wasm_plugin_telegram::telegram::{
    Attachment, Connect, Dialog, Download, Failure, Listing, Media, Message, Muted, News, Page,
    Part, Reaction, Source, Step, Telegram,
};
use wasm_plugin_telegram::{Clock, Identity, Secrets, Session};

/// Friday, 25 December 2026, 20:02.
pub const NOW: i64 = 1_798_228_920;

pub fn clock() -> Clock {
    Clock::new(|| NOW)
}

/// Creates a message whose time increases with its number.
pub fn from(sender: &str, id: i32) -> Message {
    Message {
        id: MessageId(id),
        sender: sender.into(),
        is_own: false,
        time: NOW - 1000 + i64::from(id),
        content: Content::Text,
        text: format!("Message {id}"),
        original: None,
        is_edited: false,
        reactions: Vec::new(),
    }
}

pub fn own(id: i32) -> Message {
    Message { is_own: true, ..from("", id) }
}

/// Creates a chat with one person. The last message is from this person, and it is read.
pub fn dialog(id: i64, name: &str, last: i32) -> Dialog {
    Dialog {
        id: ChatId(id),
        name: name.into(),
        kind: ChatKind::Person,
        unread: 0,
        read_up_to: MessageId(last),
        muted_until: None,
        is_pinned: false,
        is_archived: false,
        has_own_numbers: false,
        last: Some(from(name, last)),
    }
}

pub fn anna(last: i32) -> Dialog {
    dialog(1, "Anna", last)
}

pub fn group(id: i64, name: &str, last: i32) -> Dialog {
    Dialog { kind: ChatKind::Group, has_own_numbers: true, ..dialog(id, name, last) }
}

/// The state of the fake Telegram, and the requests that it received.
#[derive(Default)]
pub struct World {
    pub listing: Listing,
    pub messages: HashMap<ChatId, Vec<Message>>,
    /// The correct code and password.
    pub code: String,
    pub password: Option<String>,
    /// Whether the session is valid.
    pub is_signed_in: bool,
    /// The failures of the next requests, by the name of the request.
    pub failures: Vec<(&'static str, Failure)>,
    /// All requests that change something.
    pub calls: Vec<String>,
    /// The files of the messages.
    pub files: HashMap<MessageId, (Attachment, Vec<u8>)>,
    /// The additional time for a request.
    pub slow: Option<(&'static str, Duration)>,
    /// The time for each part of a transfer.
    pub delay: Duration,
    /// The reactions for the next request.
    pub reactions: Vec<(MessageId, Vec<Reaction>)>,
    news: Option<UnboundedReceiver<Result<News, Failure>>>,
}

/// The number of bytes in a part of a download.
const PART: usize = 1000;

impl World {
    /// Adds the message of the user to a chat.
    fn deliver(
        &mut self,
        chat: ChatId,
        content: Content,
        text: &str,
        original: Option<MessageId>,
    ) -> Message {
        let listed = self.listing.dialogs.iter().filter_map(|dialog| dialog.last.as_ref());
        let known = self.messages.values().flatten().chain(listed).map(|message| message.id.0);
        let id = known.max().unwrap_or(0) + 1;
        let original = original.map(Original::whole);
        let message = Message { content, text: text.into(), original, ..own(id) };
        self.messages.entry(chat).or_default().push(message.clone());
        message
    }

    fn take(&mut self, call: &str) -> Option<Failure> {
        let index = self.failures.iter().position(|(name, _)| *name == call)?;
        Some(self.failures.remove(index).1)
    }
}

/// A fake Telegram without a network.
#[derive(Clone, Default)]
pub struct Fake {
    pub world: Rc<RefCell<World>>,
}

pub type NewsSender = UnboundedSender<Result<News, Failure>>;

impl Fake {
    pub fn new(dialogs: Vec<Dialog>) -> (Self, NewsSender) {
        let (sender, news) = unbounded_channel();
        let listing = Listing { dialogs, muted: Muted::default() };
        let world = World { listing, is_signed_in: true, news: Some(news), ..World::default() };
        (Self { world: Rc::new(RefCell::new(world)) }, sender)
    }

    pub fn fail(&self, call: &'static str, failure: Failure) {
        self.world.borrow_mut().failures.push((call, failure));
    }

    pub fn calls(&self) -> Vec<String> {
        std::mem::take(&mut self.world.borrow_mut().calls)
    }

    /// Waits for a short time, and then returns the failure of the test, if there is one.
    async fn work(&self, call: &'static str) -> Result<RefMut<'_, World>, Failure> {
        let slow = self.world.borrow().slow.filter(|(name, _)| *name == call);
        sleep(Duration::from_millis(10) + slow.map_or_default(|(_, time)| time)).await;
        let mut world = self.world.borrow_mut();
        match world.take(call) {
            Some(failure) => Err(failure),
            None => Ok(world),
        }
    }
}

pub fn offline() -> Failure {
    Failure::Offline("the cable is out".into())
}

impl Connect for Fake {
    type Telegram = Self;

    fn connect(&self, _: &Identity, session: Option<&Session>) -> Result<Self, Failure> {
        let mut world = self.world.borrow_mut();
        if let Some(failure) = world.take("connect") {
            return Err(failure);
        }
        world.is_signed_in &= session.is_some();
        drop(world);
        Ok(self.clone())
    }
}

/// A download from the fake Telegram.
#[derive(Debug)]
pub struct Transfer {
    fake: Fake,
    attachment: Attachment,
    parts: Vec<Vec<u8>>,
}

impl fmt::Debug for Fake {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Fake")
    }
}

impl Download for Transfer {
    fn attachment(&self) -> &Attachment {
        &self.attachment
    }

    async fn next(&mut self) -> Result<Option<Vec<u8>>, Failure> {
        let delay = self.fake.world.borrow().delay;
        sleep(delay).await;
        drop(self.fake.work("part").await?);
        Ok(self.parts.pop())
    }
}

impl Telegram for Fake {
    type Download = Transfer;
    /// The name and the content of a file.
    type Uploaded = (String, Vec<u8>);

    async fn download(
        &self,
        _: ChatId,
        message: MessageId,
        part: Part,
    ) -> Result<Transfer, Failure> {
        let mut world = self.work("download").await?;
        world.calls.push(format!("download {part:?} of {}", message.0));
        let missing = || Failure::Refused("The message was deleted".into());
        let (attachment, bytes) = world.files.get(&message).cloned().ok_or_else(missing)?;
        let parts = bytes.chunks(PART).rev().map(<[u8]>::to_vec).collect();
        Ok(Transfer { fake: self.clone(), attachment, parts })
    }

    async fn upload(
        &self,
        source: Source<'_>,
        name: String,
        size: u64,
    ) -> Result<(String, Vec<u8>), Failure> {
        drop(self.work("upload").await?);
        let mut bytes = Vec::new();
        while (bytes.len() as u64) < size {
            let mut part = vec![0; PART];
            let count = source.read(&mut part).await.unwrap();
            bytes.extend_from_slice(&part[..count]);
            let delay = self.world.borrow().delay;
            sleep(delay).await;
        }
        Ok((name, bytes))
    }

    async fn send_file(
        &self,
        chat: ChatId,
        (name, bytes): (String, Vec<u8>),
        media: Media,
        text: &str,
        original: Option<MessageId>,
    ) -> Result<Option<Message>, Failure> {
        let mut world = self.work("send_file").await?;
        let content = match &media {
            Media::Picture => Content::Picture { size: [4, 3] },
            Media::File => {
                let size = bytes.len() as u64;
                Content::File { kind: FileKind::Plain, name: name.clone(), size }
            }
            Media::Voice { length, .. } => {
                Content::Voice { seconds: length.as_secs().try_into().unwrap() }
            }
        };
        let form = match media {
            Media::Picture => "picture",
            Media::File => "file",
            Media::Voice { .. } => "voice message",
        };
        world.calls.push(format!("send the {form} {name} to {}: {text}", chat.0));
        let message = world.deliver(chat, content, text, original);
        let (media_type, size) = (String::new(), bytes.len() as u64);
        let attachment = Attachment { name, media_type, size, time: NOW };
        world.files.insert(message.id, (attachment, bytes));
        Ok(Some(message))
    }

    async fn mark_played(&self, chat: ChatId, message: MessageId) -> Result<(), Failure> {
        let mut world = self.work("mark_played").await?;
        world.calls.push(format!("played {} of {}", message.0, chat.0));
        Ok(())
    }

    fn session(&self) -> Session {
        Session(b"fake key".to_vec())
    }

    async fn is_signed_in(&self) -> Result<bool, Failure> {
        Ok(self.work("is_signed_in").await?.is_signed_in)
    }

    async fn ask_for_code(&self, phone: &str) -> Result<(), Failure> {
        self.work("ask_for_code").await?.calls.push(format!("code for {phone}"));
        Ok(())
    }

    async fn enter_code(&self, code: &str) -> Result<Step, Failure> {
        let mut world = self.work("enter_code").await?;
        if code != world.code {
            return Ok(Step::Wrong);
        }
        if world.password.is_some() {
            return Ok(Step::Password { hint: Some("a pet".into()) });
        }
        world.is_signed_in = true;
        Ok(Step::Done)
    }

    async fn enter_password(&self, password: &str) -> Result<Step, Failure> {
        let mut world = self.work("enter_password").await?;
        world.is_signed_in = world.password.as_deref() == Some(password);
        Ok(if world.is_signed_in { Step::Done } else { Step::Wrong })
    }

    async fn sign_out(&self) -> Result<(), Failure> {
        let mut world = self.work("sign_out").await?;
        world.is_signed_in = false;
        world.calls.push("sign out".into());
        Ok(())
    }

    async fn list(&self) -> Result<Listing, Failure> {
        Ok(self.work("list").await?.listing.clone())
    }

    async fn messages(
        &self,
        chat: ChatId,
        before: Option<MessageId>,
        count: usize,
    ) -> Result<Page, Failure> {
        let world = self.work("messages").await?;
        let all = world.messages.get(&chat).map_or_default(Vec::as_slice);
        let end = before.map_or(all.len(), |before| {
            all.iter().take_while(|message| message.id < before).count()
        });
        let messages = all[end.saturating_sub(count)..end].to_vec();
        Ok(Page { is_start: messages.len() < count, messages })
    }

    async fn find(&self, chat: ChatId, messages: &[MessageId]) -> Result<Vec<Message>, Failure> {
        let mut world = self.work("find").await?;
        let ids: Vec<_> = messages.iter().map(|message| message.0).collect();
        world.calls.push(format!("find {ids:?} in {}", chat.0));
        let all = world.messages.get(&chat).into_iter().flatten();
        Ok(all.filter(|message| messages.contains(&message.id)).cloned().collect())
    }

    async fn send(
        &self,
        chat: ChatId,
        text: &str,
        original: Option<MessageId>,
    ) -> Result<Option<Message>, Failure> {
        let mut world = self.work("send").await?;
        world.calls.push(format!("send to {}: {text}", chat.0));
        Ok(Some(world.deliver(chat, Content::Text, text, original)))
    }

    async fn edit(&self, chat: ChatId, message: MessageId, text: &str) -> Result<(), Failure> {
        let mut world = self.work("edit").await?;
        world.calls.push(format!("edit {} of {}: {text}", message.0, chat.0));
        Ok(())
    }

    async fn delete(&self, chat: ChatId, message: MessageId) -> Result<(), Failure> {
        let mut world = self.work("delete").await?;
        world.calls.push(format!("delete {} of {}", message.0, chat.0));
        Ok(())
    }

    async fn react(
        &self,
        chat: ChatId,
        message: MessageId,
        emoji: Option<&str>,
    ) -> Result<(), Failure> {
        let mut world = self.work("react").await?;
        world.calls.push(format!("react {emoji:?} to {} of {}", message.0, chat.0));
        Ok(())
    }

    async fn reactions(
        &self,
        chat: ChatId,
        messages: &[MessageId],
    ) -> Result<Vec<(MessageId, Vec<Reaction>)>, Failure> {
        let mut world = self.work("reactions").await?;
        let list: Vec<_> = messages.iter().map(|message| message.0).collect();
        world.calls.push(format!("reactions to {list:?} of {}", chat.0));
        Ok(std::mem::take(&mut world.reactions))
    }

    async fn mark_read(&self, chat: ChatId, up_to: MessageId) -> Result<(), Failure> {
        let mut world = self.work("mark_read").await?;
        world.calls.push(format!("read {} up to {}", chat.0, up_to.0));
        Ok(())
    }

    async fn news(&self) -> Result<News, Failure> {
        // The receiver returns to the world when the caller stops waiting.
        struct Waiting<'a>(&'a Fake, Option<UnboundedReceiver<Result<News, Failure>>>);
        impl Drop for Waiting<'_> {
            fn drop(&mut self) {
                self.0.world.borrow_mut().news = self.1.take();
            }
        }
        let news = self.world.borrow_mut().news.take();
        let mut waiting = Waiting(self, news);
        match &mut waiting.1 {
            Some(news) => match news.recv().await {
                Some(news) => news,
                None => pending().await,
            },
            None => panic!("two callers wait for news"),
        }
    }
}

/// The editor on the other side of the calls, with a keyring, files and sound in memory.
#[derive(Default)]
pub struct Computer {
    /// The entry in the keyring.
    pub secret: RefCell<Option<Vec<u8>>>,
    /// The error of each call for the keyring, and the one of a save.
    pub locked: Cell<Option<&'static str>>,
    pub full: Cell<Option<&'static str>>,
    /// The files that the user has selected.
    pub selected: RefCell<HashMap<FileId, Vec<u8>>>,
    /// The new files, by their names. A file that is not complete has the extension `part`.
    pub downloads: RefCell<BTreeMap<String, Vec<u8>>>,
    /// What the speaker and the microphone did.
    pub sound: RefCell<Vec<String>>,
    pub sound_error: Cell<Option<&'static str>>,
    device: RefCell<Device>,
}

/// The state of the speaker and the microphone.
#[derive(Default)]
struct Device {
    /// The parts that wait for the speaker, with their ends and their lengths.
    waiting: VecDeque<(RequestId, Instant, bool)>,
    start: Option<Instant>,
    recording: Option<(RequestId, Instant)>,
}

/// The time between two parts of a recording.
const TICK: Duration = Duration::from_millis(100);

impl Computer {
    pub fn with_secrets() -> Self {
        let bytes = secrets().to_bytes();
        Self { secret: RefCell::new(Some(bytes)), ..Self::default() }
    }

    pub fn has_secrets(&self) -> bool {
        self.secret.borrow().is_some()
    }

    pub fn names(&self) -> Vec<String> {
        self.downloads.borrow().keys().cloned().collect()
    }

    /// Handles the calls of the plugin until its end. `reply` gets the outcomes, and `other` gets the
    /// messages for the window.
    pub async fn run(
        &self,
        mut messages: UnboundedReceiver<FromPlugin>,
        reply: impl Fn(ToPlugin),
        other: impl Fn(FromPlugin),
    ) {
        loop {
            select! {
                message = messages.recv() => match message {
                    None => return,
                    Some(FromPlugin::Call { request, call }) => self.answer(request, call, &reply),
                    Some(message) => other(message),
                },
                () = self.wait() => self.work(&reply),
            }
        }
    }

    fn answer(&self, request: RequestId, call: Call, reply: &impl Fn(ToPlugin)) {
        let mut downloads = self.downloads.borrow_mut();
        let failed = |reason: &str| Err(Problem::Failed(reason.into()));
        let locked = self.locked.get().map(failed);
        let result = match call {
            Call::LoadSecret { .. } => {
                locked.unwrap_or_else(|| Ok(Outcome::Secret(self.secret.borrow().clone())))
            }
            Call::SaveSecret { value, .. } => {
                locked.or(self.full.get().map(failed)).unwrap_or_else(|| {
                    self.secret.replace(Some(value));
                    Ok(Outcome::Done)
                })
            }
            Call::DeleteSecret { .. } => locked.unwrap_or_else(|| {
                self.secret.replace(None);
                Ok(Outcome::Done)
            }),
            Call::Read { file, start, length } => {
                let selected = self.selected.borrow();
                let start = usize::try_from(start).unwrap();
                let rest = &selected[&file][start..];
                Ok(Outcome::Content(rest[..rest.len().min(length as usize)].to_vec()))
            }
            Call::Create { name } => {
                downloads.insert(format!("{name}.part"), Vec::new());
                Ok(Outcome::Created { file: FileId(99) })
            }
            Call::Append { content, .. } => {
                downloads.values_mut().next_back().unwrap().extend(content);
                Ok(Outcome::Done)
            }
            Call::Finish { file: FileId(99), is_complete } => {
                let (name, content) = downloads.pop_last().unwrap();
                let path = name.strip_suffix(".part").unwrap().to_owned();
                if is_complete {
                    downloads.insert(path.clone(), content);
                }
                Ok(Outcome::Finished { path })
            }
            Call::Finish { .. } => Ok(Outcome::Done),
            Call::Play { samples, is_end } => return self.play(request, &samples, is_end, reply),
            Call::Record => {
                self.sound.borrow_mut().push("record".into());
                self.device.borrow_mut().recording = Some((request, Instant::now() + TICK));
                return;
            }
            Call::StopPlayback => {
                let mut device = self.device.borrow_mut();
                if device.start.take().is_some() {
                    self.sound.borrow_mut().push("stop".into());
                }
                for (request, ..) in device.waiting.drain(..) {
                    reply(ToPlugin::Replied {
                        request,
                        result: failed("The playback has stopped"),
                    });
                }
                Ok(Outcome::Done)
            }
            Call::StopRecording => {
                if let Some((request, _)) = self.device.borrow_mut().recording.take() {
                    reply(ToPlugin::Replied { request, result: Ok(Outcome::Done) });
                }
                Ok(Outcome::Done)
            }
            // Telegram does not use the calls of later versions.
            _ => Err(Problem::NotAllowed),
        };
        reply(ToPlugin::Replied { request, result });
    }

    fn play(&self, request: RequestId, samples: &[i16], is_end: bool, reply: &impl Fn(ToPlugin)) {
        if let Some(error) = self.sound_error.get() {
            let result = Err(Problem::Failed(error.into()));
            return reply(ToPlugin::Replied { request, result });
        }
        let mut device = self.device.borrow_mut();
        if device.start.is_none() {
            self.sound.borrow_mut().push("play".into());
            device.start = Some(Instant::now());
        }
        let last = device.waiting.back().map_or_else(Instant::now, |(_, end, _)| *end);
        let end = last + Duration::from_millis(samples.len() as u64 * 1000 / u64::from(RATE));
        device.waiting.push_back((request, end, is_end));
    }

    /// Waits for the next moment at which the speaker or the microphone has something to do.
    async fn wait(&self) {
        let next = {
            let device = self.device.borrow();
            let play = device.waiting.front().map(|(_, end, _)| *end);
            let record = device.recording.map(|(_, next)| next);
            play.into_iter().chain(record).min()
        };
        match next {
            Some(next) => sleep_until(next).await,
            None => pending().await,
        }
    }

    fn work(&self, reply: &impl Fn(ToPlugin)) {
        let mut device = self.device.borrow_mut();
        let now = Instant::now();
        while let Some((request, _, is_end)) =
            device.waiting.pop_front_if(|(_, end, _)| *end <= now)
        {
            if is_end && let Some(start) = device.start.take() {
                self.sound.borrow_mut().push(format!("end at {:?}", start.elapsed()));
            }
            reply(ToPlugin::Replied { request, result: Ok(Outcome::Done) });
        }
        if let Some((request, next)) = device.recording.filter(|(_, next)| *next <= now) {
            if let Some(error) = self.sound_error.get() {
                device.recording = None;
                let result = Err(Problem::Failed(error.into()));
                return reply(ToPlugin::Replied { request, result });
            }
            device.recording = Some((request, next + TICK));
            let tone = (0..RATE / 10).map(|index| if index / 50 % 2 == 0 { 9000 } else { -9000 });
            reply(ToPlugin::Service(ServiceEvent::Recorded(tone.collect())));
        }
    }
}

pub fn secrets() -> Secrets {
    let identity = Identity { api_id: 1, api_hash: "a".repeat(32) };
    Secrets { identity, session: Session(b"fake key".to_vec()) }
}

/// Runs a test with the calls of a plugin to this computer.
pub async fn with_calls<T>(computer: &Computer, test: impl AsyncFnOnce(&Rc<Calls>) -> T) -> T {
    let (sender, messages) = unbounded_channel();
    let calls = Rc::new(Calls::new(sender));
    let reply = |message| drop(calls.receive(message));
    let test = async {
        let result = test(&calls).await;
        // The last calls do not wait for an outcome.
        sleep(Duration::from_millis(1)).await;
        result
    };
    select! {
        result = test => result,
        () = computer.run(messages, reply, |message| panic!("{message:?}")) => panic!(),
    }
}
