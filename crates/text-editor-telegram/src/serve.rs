use std::cell::RefCell;
use std::collections::HashMap;
use std::pin::pin;
use std::sync::Arc;
use std::time::Duration;

use text_editor_telegram_protocol::{
    Answer, Call, Chat, ChatId, Event, FromTelegram, MessageId, Problem, Reply, Request, State,
    VERSION,
};
use tokio::select;
use tokio::sync::Notify;
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::time::{sleep, timeout};

use crate::account::{Account, Told, worded};
use crate::clock::Clock;
use crate::sign_in::{sign_out, with};
use crate::telegram::{Connect, Failure, News, Telegram};
use crate::vault::{Kept, Vault};

/// How many messages of a chat come at once.
pub const PAGE: usize = 50;
/// The longest message that Telegram takes, in units of UTF-16.
pub const LONGEST_TEXT: usize = 4096;

/// How long Telegram can take for one answer.
const LIMIT: Duration = Duration::from_secs(30);
/// A list of many chats comes in more than one part.
const LIST_LIMIT: Duration = Duration::from_secs(120);
/// The first and the longest pause before the next try without a connection.
const PAUSES: [Duration; 2] = [Duration::from_secs(2), Duration::from_secs(60)];
/// The computer can sleep for a time, so the program looks at the clock this often.
const LOOK: Duration = Duration::from_secs(60);

/// Why the work with a connection ends.
enum End {
    /// The window has gone.
    Closed,
    SignedOut,
    Failure(Failure),
}

struct Client<'a, T, F> {
    telegram: T,
    account: RefCell<Account>,
    /// The list that the window has.
    shown: RefCell<Option<Vec<Chat>>>,
    /// What the user has seen and Telegram does not know yet.
    owed: RefCell<HashMap<ChatId, MessageId>>,
    clock: &'a Clock,
    tell: &'a F,
}

/// Answers the calls of one window until its connection or the session ends.
pub async fn serve(
    connect: &impl Connect,
    vault: &Arc<impl Vault>,
    clock: &Clock,
    mut requests: UnboundedReceiver<Request>,
    tell: impl Fn(FromTelegram),
) {
    let state = |state| tell(FromTelegram::Event(Event::State(state)));
    if !greet(&mut requests, &tell).await {
        return;
    }
    state(State::Connecting);
    let telegram = match with(vault, Vault::load).await {
        Ok(Kept::Secrets(secrets)) => connect.connect(&secrets.identity, Some(&secrets.session)),
        Ok(Kept::Nothing) => return state(State::SignedOut),
        Ok(Kept::Damaged) => {
            return state(State::Failed("The entry in the store is damaged. Sign in again".into()));
        }
        Err(error) => return state(State::Failed(error)),
    };
    let telegram = match telegram {
        Ok(telegram) => telegram,
        Err(Failure::SignedOut) => return state(State::SignedOut),
        Err(failure) => return state(State::Failed(failure.to_string())),
    };
    let client = Client {
        telegram,
        account: RefCell::default(),
        shown: RefCell::default(),
        owed: RefCell::default(),
        clock,
        tell: &tell,
    };
    let mut pause = PAUSES[0];
    loop {
        let end = match client.load().await {
            Ok(()) => {
                pause = PAUSES[0];
                state(State::Online);
                client.show();
                client.run(&mut requests, vault).await
            }
            Err(failure) => End::Failure(failure),
        };
        match end {
            End::Closed => return,
            End::SignedOut | End::Failure(Failure::SignedOut) => return state(State::SignedOut),
            End::Failure(Failure::Broken(reason)) => return state(State::Failed(reason)),
            End::Failure(Failure::Offline(reason) | Failure::Refused(reason)) => {
                state(State::Offline(reason));
            }
        }
        if !client.wait(pause, &mut requests).await {
            return;
        }
        pause = (pause * 2).min(PAUSES[1]);
    }
}

/// Compares the versions. It returns whether the window can go on.
async fn greet(requests: &mut UnboundedReceiver<Request>, tell: &impl Fn(FromTelegram)) -> bool {
    while let Some(Request { id, call }) = requests.recv().await {
        let result = match call {
            Call::Hello { version: VERSION } => Ok(Answer::Hello { version: VERSION }),
            Call::Hello { .. } => Err(Problem::Version { program: VERSION }),
            _ => Err(Problem::NoHello),
        };
        let is_done = result.is_ok();
        tell(FromTelegram::Reply(Reply { id, result }));
        if is_done {
            return true;
        }
    }
    false
}

/// Gives up after a while.
async fn within<T>(
    limit: Duration,
    work: impl Future<Output = Result<T, Failure>>,
) -> Result<T, Failure> {
    let late = || Err(Failure::Offline("Telegram does not answer".into()));
    timeout(limit, work).await.unwrap_or_else(|_| late())
}

fn problem(failure: &Failure) -> Problem {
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

    fn reply(&self, id: u64, result: Result<Answer, Problem>) {
        (self.tell)(FromTelegram::Reply(Reply { id, result }));
    }

    /// Sends the list, if it differs from the one that the window has.
    fn show(&self) {
        let chats = self.account.borrow().chats(self.clock);
        let mut shown = self.shown.borrow_mut();
        if shown.as_ref() != Some(&chats) {
            *shown = Some(chats.clone());
            self.event(Event::Chats(chats));
        }
    }

    /// Gets the list from Telegram, and tells it what the user has seen without a connection.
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

    /// Handles calls and news at the same time.
    async fn run(&self, requests: &mut UnboundedReceiver<Request>, vault: &Arc<impl Vault>) -> End {
        let stop = Notify::new();
        let mut work = pin!(self.work(requests, vault, &stop));
        let mut listen = pin!(self.listen());
        select! {
            end = &mut work => end.unwrap_or(End::Closed),
            failure = &mut listen => {
                // A call that runs gets its answer first.
                stop.notify_one();
                work.await.unwrap_or(End::Failure(failure))
            }
        }
    }

    /// Answers one call after the other, so that messages keep their order. It returns nothing when
    /// it had to stop.
    async fn work(
        &self,
        requests: &mut UnboundedReceiver<Request>,
        vault: &Arc<impl Vault>,
        stop: &Notify,
    ) -> Option<End> {
        loop {
            let request = select! {
                biased;
                () = stop.notified() => return None,
                request = requests.recv() => request,
            };
            let Some(Request { id, call }) = request else { return Some(End::Closed) };
            let failure = match call {
                Call::Hello { .. } => {
                    self.reply(id, Ok(Answer::Hello { version: VERSION }));
                    None
                }
                Call::Read { chat, before } => self.read(id, chat, before).await.err(),
                Call::Send { chat, text } => self.send(id, chat, &text).await.err(),
                Call::Seen { chat, message } => {
                    let seen = self.see(chat, message).await;
                    self.show();
                    seen.err()
                }
                Call::SignOut => match sign_out(&self.telegram, vault).await {
                    Ok(()) => {
                        self.reply(id, Ok(Answer::Done));
                        return Some(End::SignedOut);
                    }
                    Err(failure) => {
                        self.reply(id, Err(problem(&failure)));
                        Some(failure)
                    }
                },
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
            Ok(messages) => {
                self.account.borrow_mut().read(chat, &messages);
                let is_start = messages.len() < PAGE;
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

    async fn send(&self, id: u64, chat: ChatId, text: &str) -> Result<(), Failure> {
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
        match within(LIMIT, self.telegram.send(chat, text)).await {
            Ok(message) => {
                let sent = message.as_ref().map(|message| worded(message, self.clock));
                self.reply(id, Ok(Answer::Sent(sent)));
                if let Some(message) = message {
                    self.account.borrow_mut().hear(News::Message { chat, message });
                    self.show();
                }
                Ok(())
            }
            Err(failure) => {
                let problem = match &failure {
                    Failure::Offline(_) => Problem::Unsure,
                    other => problem(other),
                };
                self.reply(id, Err(problem));
                Err(failure)
            }
        }
    }

    /// Tells Telegram that the user has seen a chat. Without a connection, this waits for the next
    /// one.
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

    /// Follows the news until there is no connection any more.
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

    /// Waits without a connection. It returns whether the window is still there.
    async fn wait(&self, pause: Duration, requests: &mut UnboundedReceiver<Request>) -> bool {
        let mut pause = pin!(sleep(pause));
        loop {
            let request = select! {
                () = &mut pause => return true,
                request = requests.recv() => request,
            };
            let Some(Request { id, call }) = request else { return false };
            match call {
                Call::Hello { .. } => self.reply(id, Ok(Answer::Hello { version: VERSION })),
                Call::Seen { chat, message } => self.owe(chat, message),
                _ => self.reply(id, Err(Problem::Offline)),
            }
        }
    }
}
