#![allow(dead_code, reason = "each test program uses its own part")]
#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

use std::cell::{RefCell, RefMut};
use std::collections::HashMap;
use std::future::pending;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use jiff::tz::TimeZone;
use text_editor_telegram::telegram::{
    Connect, Dialog, Failure, Listing, Message, Muted, News, Step, Telegram,
};
use text_editor_telegram::{Clock, Identity, Kept, Secrets, Session, Vault};
use text_editor_telegram_protocol::{ChatId, ChatKind, Content, MessageId};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::time::sleep;

/// Friday, 25 December 2026, 20:02.
pub const NOW: i64 = 1_798_228_920;

pub fn clock() -> Clock {
    Clock::new(TimeZone::UTC, || NOW)
}

/// A message whose number also says how late it is.
pub fn from(sender: &str, id: i32) -> Message {
    Message {
        id: MessageId(id),
        sender: sender.into(),
        is_own: false,
        time: NOW - 1000 + i64::from(id),
        content: Content::Text,
        text: format!("Message {id}"),
    }
}

pub fn own(id: i32) -> Message {
    Message { is_own: true, ..from("", id) }
}

/// A chat with one person, who wrote the last message. The user has seen it.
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

/// What the made-up Telegram knows, and what it was asked.
#[derive(Default)]
pub struct World {
    pub listing: Listing,
    pub messages: HashMap<ChatId, Vec<Message>>,
    /// The code and the password that are right.
    pub code: String,
    pub password: Option<String>,
    /// Whether the key of the session is one that Telegram knows.
    pub is_signed_in: bool,
    /// What goes wrong next, by the name of the call.
    pub failures: Vec<(&'static str, Failure)>,
    /// All calls that change something at Telegram.
    pub calls: Vec<String>,
    news: Option<UnboundedReceiver<Result<News, Failure>>>,
}

impl World {
    fn take(&mut self, call: &str) -> Option<Failure> {
        let index = self.failures.iter().position(|(name, _)| *name == call)?;
        Some(self.failures.remove(index).1)
    }
}

/// A made-up Telegram without a network.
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

    /// Takes a moment, and then fails if the test wants that.
    async fn work(&self, call: &'static str) -> Result<RefMut<'_, World>, Failure> {
        sleep(Duration::from_millis(10)).await;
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

impl Telegram for Fake {
    fn session(&self) -> Session {
        Session(b"made-up key".to_vec())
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
    ) -> Result<Vec<Message>, Failure> {
        let world = self.work("messages").await?;
        let all = world.messages.get(&chat).map_or_default(Vec::as_slice);
        let end = before.map_or(all.len(), |before| {
            all.iter().take_while(|message| message.id < before).count()
        });
        Ok(all[end.saturating_sub(count)..end].to_vec())
    }

    async fn send(&self, chat: ChatId, text: &str) -> Result<Option<Message>, Failure> {
        let mut world = self.work("send").await?;
        world.calls.push(format!("send to {}: {text}", chat.0));
        let listed = world.listing.dialogs.iter().filter_map(|dialog| dialog.last.as_ref());
        let known = world.messages.values().flatten().chain(listed).map(|message| message.id.0);
        let message = Message { text: text.into(), ..own(known.max().unwrap_or(0) + 1) };
        world.messages.entry(chat).or_default().push(message.clone());
        Ok(Some(message))
    }

    async fn mark_read(&self, chat: ChatId, up_to: MessageId) -> Result<(), Failure> {
        let mut world = self.work("mark_read").await?;
        world.calls.push(format!("read {} up to {}", chat.0, up_to.0));
        Ok(())
    }

    async fn news(&self) -> Result<News, Failure> {
        // The receiver goes back into the world when the caller stops to wait.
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

/// A store in memory.
#[derive(Default)]
pub struct Memory {
    pub kept: Mutex<Kept>,
    /// What each call says.
    pub error: Option<&'static str>,
    /// What only a save says.
    pub save_error: Option<&'static str>,
}

impl Memory {
    pub fn full() -> Arc<Self> {
        Arc::new(Self { kept: Mutex::new(Kept::Secrets(secrets())), ..Self::default() })
    }

    pub fn has_secrets(&self) -> bool {
        matches!(*self.kept.lock().unwrap(), Kept::Secrets(_))
    }

    fn check(&self) -> Result<(), String> {
        self.error.map_or(Ok(()), |error| Err(error.into()))
    }
}

pub fn secrets() -> Secrets {
    let identity = Identity { api_id: 1, api_hash: "a".repeat(32) };
    Secrets { identity, session: Session(b"made-up key".to_vec()) }
}

impl Vault for Memory {
    fn load(&self) -> Result<Kept, String> {
        self.check()?;
        Ok(self.kept.lock().unwrap().clone())
    }

    fn save(&self, secrets: &Secrets) -> Result<(), String> {
        self.check()?;
        self.save_error.map_or(Ok(()), |error| Err(error.to_owned()))?;
        *self.kept.lock().unwrap() = Kept::Secrets(secrets.clone());
        Ok(())
    }

    fn delete(&self) -> Result<(), String> {
        self.check()?;
        *self.kept.lock().unwrap() = Kept::Nothing;
        Ok(())
    }
}
