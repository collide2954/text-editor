//! The client. It handles the requests of the user, and keeps the connection to Telegram.

use std::cell::RefCell;
use std::collections::HashMap;
use std::future::pending;
use std::pin::pin;
use std::time::Duration;

use text_editor_interface::Calls;
use text_editor_interface::clock::Clock;
use tokio::select;
use tokio::sync::Notify;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::time::{sleep, timeout};

use crate::account::{Account, Told, listed, worded};
use crate::messages::{
    Answer, Call, Chat, ChatId, Content, Event, FromTelegram, MessageId, Problem, Question, Reply,
    Request, Secret, State,
};
use crate::secrets::{self, Kept};
use crate::sign_in::{Ask, sign_in, sign_out};
use crate::telegram::{Connect, Failure, Message, News, Page, Reaction, Telegram};
use crate::transfer::{Jobs, LONGEST_CAPTION, is_long, long_caption, unsure};

/// The number of messages in one response.
pub const PAGE: usize = 50;
/// The maximum length of a message in UTF-16 code units.
pub const LONGEST_TEXT: usize = 4096;

/// The timeout of a request.
pub const LIMIT: Duration = Duration::from_secs(30);
/// The timeout of a message. The parts of an upload that are already in the queue can delay it.
pub const SEND_LIMIT: Duration = Duration::from_secs(90);
/// The timeout of the list of chats, which can need several requests.
const LIST_LIMIT: Duration = Duration::from_secs(120);
/// The first and the longest delay before a new connection.
const PAUSES: [Duration; 2] = [Duration::from_secs(2), Duration::from_secs(60)];
/// The longest time between two checks of the clock, because the computer can be suspended.
const LOOK: Duration = Duration::from_secs(60);
/// The time between two requests for the reactions to visible messages. Telegram recommends
/// 15 to 30 seconds.
const WATCH: Duration = Duration::from_secs(20);

/// The reason why a connection ends.
enum End {
    /// There will be no more requests.
    Closed,
    SignedOut,
    Failure(Failure),
}

pub struct Client<'a, T, F> {
    pub telegram: T,
    pub account: RefCell<Account>,
    /// The last list that was sent to the window.
    shown: RefCell<Option<Vec<Chat>>>,
    /// The read messages that Telegram does not have yet.
    owed: RefCell<HashMap<ChatId, MessageId>>,
    /// The visible messages whose reactions can change without an update.
    watched: RefCell<Option<(ChatId, Vec<MessageId>)>>,
    watching: Notify,
    pub clock: &'a Clock,
    pub calls: &'a Calls,
    pub jobs: Jobs,
    pub tell: &'a F,
}

/// Handles the requests until there are no more or the client fails.
pub async fn serve(
    connect: &impl Connect,
    clock: &Clock,
    calls: &Calls,
    mut requests: UnboundedReceiver<Request>,
    tell: impl Fn(FromTelegram),
) {
    let state = |state| tell(FromTelegram::Event(Event::State(state)));
    loop {
        state(State::Connecting);
        let telegram = match secrets::load(calls).await {
            Ok(Kept::Secrets(secrets)) => {
                connect.connect(&secrets.identity, Some(&secrets.session))
            }
            // The sign-in explains a damaged entry.
            Ok(Kept::Nothing | Kept::Damaged) => Err(Failure::SignedOut),
            Err(error) => Err(Failure::Broken(error)),
        };
        let is_signed_out = match telegram {
            Ok(telegram) => talk(telegram, clock, calls, &mut requests, &tell).await,
            Err(Failure::SignedOut) => true,
            Err(failure) => {
                state(State::Failed(failure.to_string()));
                false
            }
        };
        if !is_signed_out {
            return;
        }
        state(State::SignedOut);
        if !wait_for_sign_in(connect, calls, &mut requests, &tell).await {
            return;
        }
    }
}

/// Handles the requests of a user who is signed in. Returns whether the session has ended, or
/// `false` if there are no more requests or the client failed.
async fn talk(
    telegram: impl Telegram,
    clock: &Clock,
    calls: &Calls,
    requests: &mut UnboundedReceiver<Request>,
    tell: &impl Fn(FromTelegram),
) -> bool {
    let (jobs, queue) = Jobs::new();
    let (sorted, mut online) = unbounded_channel();
    let client = Client {
        telegram,
        account: RefCell::default(),
        shown: RefCell::default(),
        owed: RefCell::default(),
        watched: RefCell::default(),
        watching: Notify::new(),
        clock,
        calls,
        jobs,
        tell,
    };
    select! {
        is_signed_out = client.follow(&mut online) => is_signed_out,
        () = client.run_jobs(queue) => false,
        () = client.sort(requests, sorted) => false,
    }
}

/// Signs in when the user requests it. Returns `false` if there are no more requests.
async fn wait_for_sign_in(
    connect: &impl Connect,
    calls: &Calls,
    requests: &mut UnboundedReceiver<Request>,
    tell: &impl Fn(FromTelegram),
) -> bool {
    let reply = |id, result| tell(FromTelegram::Reply(Reply { id, result }));
    while let Some(Request { id, call }) = requests.recv().await {
        if call != Call::SignIn {
            refuse(id, &call, tell);
            continue;
        }
        let requests = &mut *requests;
        let mut user = Prompts { id, requests, tell, is_canceled: false };
        let result = sign_in(connect, calls, &mut user).await;
        let is_canceled = user.is_canceled;
        match result {
            Ok(()) => {
                reply(id, Ok(Answer::Done));
                return true;
            }
            Err(_) if is_canceled => reply(id, Err(Problem::Canceled)),
            Err(error) => reply(id, Err(Problem::System(error))),
        }
    }
    false
}

/// Replies to a request of a user who is not signed in.
fn refuse(id: u64, call: &Call, tell: &impl Fn(FromTelegram)) {
    // The others are without a reply.
    let is_silent = matches!(
        call,
        Call::Answer { .. } | Call::Cancel { .. } | Call::Seen { .. } | Call::Watch { .. }
    );
    if !is_silent {
        tell(FromTelegram::Reply(Reply { id, result: Err(Problem::SignedOut) }));
    }
}

/// The prompts for the sign-in that the request with this ID started.
struct Prompts<'a, F> {
    id: u64,
    requests: &'a mut UnboundedReceiver<Request>,
    tell: &'a F,
    is_canceled: bool,
}

impl<F: Fn(FromTelegram)> Ask for Prompts<'_, F> {
    async fn ask(&mut self, question: &Question) -> Option<String> {
        (self.tell)(FromTelegram::Event(Event::Question(question.clone())));
        while let Some(Request { id, call }) = self.requests.recv().await {
            match call {
                Call::Answer { text: Secret(text) } => return Some(text),
                Call::Cancel { id } if id == self.id => break,
                call => refuse(id, &call, self.tell),
            }
        }
        self.is_canceled = true;
        None
    }

    fn say(&mut self, line: &str) {
        (self.tell)(FromTelegram::Event(Event::Note(line.into())));
    }
}

/// Fails if the work takes longer than `limit`.
pub async fn within<T>(
    limit: Duration,
    work: impl Future<Output = Result<T, Failure>>,
) -> Result<T, Failure> {
    let late = || Err(Failure::Offline("Telegram did not respond".into()));
    timeout(limit, work).await.unwrap_or_else(|_| late())
}

pub fn problem(failure: &Failure) -> Problem {
    match failure {
        Failure::Offline(_) => Problem::Offline,
        Failure::SignedOut => Problem::SignedOut,
        Failure::Refused(reason) => Problem::Refused(reason.clone()),
        Failure::Broken(reason) => Problem::System(reason.clone()),
    }
}

impl<T: Telegram, F: Fn(FromTelegram)> Client<'_, T, F> {
    fn event(&self, event: Event) {
        (self.tell)(FromTelegram::Event(event));
    }

    fn change_state(&self, state: State) {
        self.event(Event::State(state));
    }

    pub fn reply(&self, id: u64, result: Result<Answer, Problem>) {
        (self.tell)(FromTelegram::Reply(Reply { id, result }));
    }

    /// Handles the requests that do not need a connection to Telegram, also while another request or
    /// the connection takes time. The others go to `online`.
    async fn sort(
        &self,
        requests: &mut UnboundedReceiver<Request>,
        online: UnboundedSender<Request>,
    ) {
        while let Some(Request { id, call }) = requests.recv().await {
            match call {
                Call::Cancel { id } => self.jobs.cancel(id),
                Call::Record => self.jobs.start(id, call),
                call => {
                    if is_long(&call) {
                        self.jobs.expect(id);
                    }
                    let _ = online.send(Request { id, call });
                }
            }
        }
        // The other tasks finish the requests, and then they see the end of the queue.
        drop(online);
        pending::<()>().await;
    }

    /// Connects again after each failure, until there are no more requests or the session ends.
    /// Returns whether the session has ended.
    async fn follow(&self, requests: &mut UnboundedReceiver<Request>) -> bool {
        let mut pause = PAUSES[0];
        loop {
            let end = match self.load().await {
                Ok(()) => {
                    pause = PAUSES[0];
                    self.change_state(State::Online);
                    self.show();
                    self.run(requests).await
                }
                Err(failure) => End::Failure(failure),
            };
            match end {
                End::Closed => return false,
                End::SignedOut | End::Failure(Failure::SignedOut) => return true,
                End::Failure(Failure::Broken(reason)) => {
                    self.change_state(State::Failed(reason));
                    return false;
                }
                End::Failure(Failure::Offline(reason) | Failure::Refused(reason)) => {
                    self.change_state(State::Offline(reason));
                }
            }
            if !self.wait(pause, requests).await {
                return false;
            }
            pause = (pause * 2).min(PAUSES[1]);
        }
    }

    /// Sends the list if it has changed.
    fn show(&self) {
        let chats = self.account.borrow().chats(self.clock);
        let mut shown = self.shown.borrow_mut();
        if shown.as_ref() != Some(&chats) {
            *shown = Some(chats.clone());
            self.event(Event::Chats(chats));
        }
    }

    /// Loads the list, and marks the messages as read that the user read without a connection.
    async fn load(&self) -> Result<(), Failure> {
        let listing = within(LIST_LIMIT, self.telegram.list()).await?;
        let outdated = self.account.borrow_mut().load(listing);
        for chat in outdated {
            self.event(Event::Outdated { chat });
        }
        let owed = self.owed.borrow().clone();
        for (chat, up_to) in owed {
            self.see(chat, up_to).await?;
        }
        Ok(())
    }

    /// Handles requests and updates at the same time.
    async fn run(&self, requests: &mut UnboundedReceiver<Request>) -> End {
        let stop = Notify::new();
        let mut work = pin!(self.work(requests, &stop));
        let mut listen = pin!(async {
            select! {
                failure = self.listen() => failure,
                failure = self.follow_reactions() => failure,
            }
        });
        select! {
            end = &mut work => end.unwrap_or(End::Closed),
            failure = &mut listen => {
                // The current request gets its reply first.
                stop.notify_one();
                work.await.unwrap_or(End::Failure(failure))
            }
        }
    }

    /// Handles the requests one after another, so that sent messages keep their order. Returns `None`
    /// after `stop`.
    async fn work(&self, requests: &mut UnboundedReceiver<Request>, stop: &Notify) -> Option<End> {
        loop {
            let request = select! {
                biased;
                () = stop.notified() => return None,
                request = requests.recv() => request,
            };
            let Some(Request { id, call }) = request else { return Some(End::Closed) };
            let failure = match call {
                Call::Read { chat, before } => self.read(id, chat, before).await.err(),
                Call::Find { chat, messages } => self.find(id, chat, &messages).await.err(),
                Call::Send { chat, text, original } => {
                    self.send(id, chat, &text, original).await.err()
                }
                Call::Edit { chat, message, text } => {
                    self.edit(id, chat, message, text).await.err()
                }
                Call::Delete { chat, message } => self.delete(id, chat, message).await.err(),
                Call::React { chat, message, emoji } => {
                    self.react(id, chat, message, emoji.as_deref()).await.err()
                }
                Call::Watch { chat, messages } => {
                    self.watch(chat, messages);
                    None
                }
                Call::Seen { chat, message } => {
                    let seen = self.see(chat, message).await;
                    self.show();
                    seen.err()
                }
                Call::SignOut => match sign_out(&self.telegram, self.calls).await {
                    Ok(()) => {
                        self.reply(id, Ok(Answer::Done));
                        return Some(End::SignedOut);
                    }
                    Err(failure) => {
                        self.reply(id, Err(problem(&failure)));
                        Some(failure)
                    }
                },
                call => {
                    self.jobs.start(id, call);
                    None
                }
            };
            if let Some(failure) = failure.filter(|failure| !matches!(failure, Failure::Refused(_)))
            {
                return Some(End::Failure(failure));
            }
        }
    }

    async fn read(&self, id: u64, chat: ChatId, before: Option<MessageId>) -> Result<(), Failure> {
        if !self.account.borrow().has(chat) {
            self.reply(id, Err(Problem::UnknownChat));
            return Ok(());
        }
        self.account.borrow_mut().open(chat);
        match within(LIMIT, self.telegram.messages(chat, before, PAGE)).await {
            Ok(Page { messages, is_start }) => {
                self.account.borrow_mut().read(chat, &messages);
                let messages = messages.iter().map(|one| worded(one, self.clock)).collect();
                self.reply(id, Ok(Answer::Messages { messages, is_start }));
                Ok(())
            }
            Err(failure) => {
                self.reply(id, Err(problem(&failure)));
                Err(failure)
            }
        }
    }

    async fn find(&self, id: u64, chat: ChatId, messages: &[MessageId]) -> Result<(), Failure> {
        if !self.account.borrow().has(chat) {
            self.reply(id, Err(Problem::UnknownChat));
            return Ok(());
        }
        let found = within(LIMIT, self.telegram.find(chat, messages)).await;
        let answer = found
            .as_ref()
            .map(|found| Answer::Found(found.iter().map(|one| worded(one, self.clock)).collect()));
        self.reply(id, answer.map_err(problem));
        found.map(drop)
    }

    async fn send(
        &self,
        id: u64,
        chat: ChatId,
        text: &str,
        original: Option<MessageId>,
    ) -> Result<(), Failure> {
        let refusal = if !self.account.borrow().has(chat) {
            Some(Problem::UnknownChat)
        } else if text.trim().is_empty() {
            Some(Problem::Refused("The message is empty".into()))
        } else if text.encode_utf16().count() > LONGEST_TEXT {
            Some(Problem::TooLong)
        } else {
            None
        };
        if let Some(refusal) = refusal {
            self.reply(id, Err(refusal));
            return Ok(());
        }
        match within(SEND_LIMIT, self.telegram.send(chat, text, original)).await {
            Ok(message) => {
                let answer = self.sent(chat, message);
                self.reply(id, Ok(answer));
                Ok(())
            }
            Err(failure) => {
                self.reply(id, Err(unsure(&failure)));
                Err(failure)
            }
        }
    }

    async fn edit(
        &self,
        id: u64,
        chat: ChatId,
        message: MessageId,
        text: String,
    ) -> Result<(), Failure> {
        let known = self.account.borrow().message(chat, message).cloned();
        let length = text.encode_utf16().count();
        let refusal = match &known {
            None => Some(Problem::Refused("The message was deleted".into())),
            Some(known) if known.content == Content::Text => {
                (length > LONGEST_TEXT).then_some(Problem::TooLong)
            }
            Some(_) => (length > LONGEST_CAPTION).then(long_caption),
        };
        let Some(known) = known.filter(|_| refusal.is_none()) else {
            self.reply(id, Err(refusal.unwrap_or(Problem::UnknownChat)));
            return Ok(());
        };
        let result = within(LIMIT, self.telegram.edit(chat, message, &text)).await;
        self.reply(id, result.as_ref().map(|()| Answer::Done).map_err(problem));
        result?;
        let message = Message { text, is_edited: true, ..known };
        self.hear(News::Edited { chat, message }).await?;
        self.show();
        Ok(())
    }

    async fn delete(&self, id: u64, chat: ChatId, message: MessageId) -> Result<(), Failure> {
        let result = within(LIMIT, self.telegram.delete(chat, message)).await;
        self.reply(id, result.as_ref().map(|()| Answer::Done).map_err(problem));
        result?;
        self.hear(News::Deleted { chat: Some(chat), messages: vec![message] }).await?;
        self.show();
        Ok(())
    }

    async fn react(
        &self,
        id: u64,
        chat: ChatId,
        message: MessageId,
        emoji: Option<&str>,
    ) -> Result<(), Failure> {
        let result = within(LIMIT, self.telegram.react(chat, message, emoji)).await;
        self.reply(id, result.as_ref().map(|()| Answer::Done).map_err(problem));
        result?;
        // Telegram also sends an update, but not in all chats.
        let reactions = self.account.borrow().with_own(chat, message, emoji);
        match reactions {
            Some(reactions) => self.hear(News::Reactions { chat, message, reactions }).await,
            None => Ok(()),
        }
    }

    /// Stores a sent message, and returns the reply for it.
    pub fn sent(&self, chat: ChatId, message: Option<Message>) -> Answer {
        let sent = message.as_ref().map(|message| worded(message, self.clock));
        if let Some(message) = message {
            self.account.borrow_mut().hear(News::Message { chat, message });
            self.show();
        }
        Answer::Sent(sent)
    }

    /// Marks a chat as read. If the connection fails, the next one repeats this.
    async fn see(&self, chat: ChatId, up_to: MessageId) -> Result<(), Failure> {
        if !self.account.borrow().is_news(chat, up_to) {
            self.owed.borrow_mut().remove(&chat);
            return Ok(());
        }
        match within(LIMIT, self.telegram.mark_read(chat, up_to)).await {
            Ok(()) => {
                self.owed.borrow_mut().remove(&chat);
                self.account.borrow_mut().see(chat, up_to);
                Ok(())
            }
            Err(Failure::Refused(_)) => {
                self.owed.borrow_mut().remove(&chat);
                Ok(())
            }
            Err(failure) => {
                self.owe(chat, up_to);
                Err(failure)
            }
        }
    }

    fn owe(&self, chat: ChatId, up_to: MessageId) {
        let mut owed = self.owed.borrow_mut();
        let old = owed.entry(chat).or_insert(up_to);
        *old = up_to.max(*old);
    }

    fn watch(&self, chat: ChatId, messages: Vec<MessageId>) {
        *self.watched.borrow_mut() = Some((chat, messages)).filter(|(_, list)| !list.is_empty());
        self.watching.notify_one();
    }

    /// Requests the reactions to the visible messages until the connection fails.
    async fn follow_reactions(&self) -> Failure {
        loop {
            if self.watched.borrow().is_none() {
                self.watching.notified().await;
                continue;
            }
            sleep(WATCH).await;
            let Some((chat, messages)) = self.watched.borrow().clone() else { continue };
            let result = match within(LIMIT, self.telegram.reactions(chat, &messages)).await {
                Ok(found) => self.hear_reactions(chat, found).await,
                Err(Failure::Refused(_)) => {
                    // The next list can be of another chat.
                    self.watched.borrow_mut().take_if(|(refused, _)| *refused == chat);
                    Ok(())
                }
                Err(failure) => Err(failure),
            };
            if let Err(failure) = result {
                return failure;
            }
        }
    }

    async fn hear_reactions(
        &self,
        chat: ChatId,
        found: Vec<(MessageId, Vec<Reaction>)>,
    ) -> Result<(), Failure> {
        for (message, reactions) in found {
            self.hear(News::Reactions { chat, message, reactions }).await?;
        }
        Ok(())
    }

    /// Handles the updates until the connection fails.
    async fn listen(&self) -> Failure {
        let mut news = pin!(self.telegram.news());
        loop {
            let next = self.account.borrow().next_change(self.clock);
            let left = next.saturating_sub(self.clock.now()).try_into().unwrap_or(0);
            let result = select! {
                result = &mut news => result,
                () = sleep(Duration::from_secs(left).clamp(Duration::from_secs(1), LOOK)) => {
                    self.show();
                    continue;
                }
            };
            news.set(self.telegram.news());
            let result = match result {
                Ok(one) => self.hear(one).await,
                Err(failure) => Err(failure),
            };
            if let Err(failure) = result {
                return failure;
            }
            self.show();
        }
    }

    async fn hear(&self, news: News) -> Result<(), Failure> {
        let chat = if let News::Message { chat, .. } = &news { Some(*chat) } else { None };
        let told = self.account.borrow_mut().hear(news);
        for told in told {
            match told {
                Told::Message(chat, message) => {
                    let message = worded(&message, self.clock);
                    self.event(Event::Message { chat, message });
                }
                Told::Reactions(chat, message, reactions) => {
                    let reactions = listed(&reactions);
                    self.event(Event::Reactions { chat, message, reactions });
                }
                Told::Deleted(chat, messages) => self.event(Event::Deleted { chat, messages }),
                Told::Stranger => {
                    self.load().await?;
                    if let Some(chat) = chat {
                        self.account.borrow_mut().ignore(chat);
                    }
                }
            }
        }
        Ok(())
    }

    /// Waits without a connection. Returns whether there can be more requests.
    async fn wait(&self, pause: Duration, requests: &mut UnboundedReceiver<Request>) -> bool {
        let mut pause = pin!(sleep(pause));
        loop {
            let request = select! {
                () = &mut pause => return true,
                request = requests.recv() => request,
            };
            let Some(Request { id, call }) = request else { return false };
            match call {
                Call::Seen { chat, message } => self.owe(chat, message),
                Call::Watch { chat, messages } => self.watch(chat, messages),
                _ => {
                    self.jobs.forget(id);
                    self.reply(id, Err(Problem::Offline));
                }
            }
        }
    }
}
