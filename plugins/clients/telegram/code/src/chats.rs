//! The buffers with the chats in the editor, and the commands of the user.

mod commands;
mod label;
mod list;
mod reactions;
mod room;

use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;

use text_editor_interface::chat::NAME;
use text_editor_interface::text::{plain_name, short};
use text_editor_interface::{
    Calls, FromPlugin, Input, Line, Mirror, ToPlugin, View, ViewId, cell, picture,
};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};

use crate::messages::{
    Answer, Call, Chat, ChatId, Event, Form, FromTelegram, MessageId, Problem, Question, Reply,
    Request, State,
};
use crate::serve::PAGE;
use label::{duration, with_plain_names};
use room::{Loaded, Room};

/// The prompt of the input.
const PROMPT: &str = "> ";
/// The maximum number of new messages that are loaded when a chat opens.
const MOST_NEW: usize = 500;

/// The view with the list. The numbers after it are for the chats.
const LIST: ViewId = ViewId(1);

/// The purpose of a request to the client.
#[derive(Debug)]
enum Asked {
    /// The newest messages of a chat. Earlier ones follow until all `new` ones are loaded.
    Newest {
        chat: ChatId,
        new: usize,
    },
    Earlier {
        chat: ChatId,
        new: usize,
    },
    /// Earlier messages until this one is loaded. `count` is the number of the requested ones.
    Until {
        chat: ChatId,
        message: MessageId,
        count: usize,
    },
    /// The originals of visible replies.
    Originals {
        chat: ChatId,
        messages: Vec<MessageId>,
    },
    /// The chat has the message until the response. `recording` is the ID of its voice message.
    Send {
        chat: ChatId,
        recording: Option<u64>,
    },
    Picture {
        chat: ChatId,
        message: MessageId,
    },
    Save {
        chat: ChatId,
    },
    Play {
        chat: ChatId,
    },
    Record {
        chat: ChatId,
    },
    /// A change to a message, which follows as an event.
    Change,
    SignIn,
    SignOut,
}

/// A sign-in that is in progress.
#[derive(Debug, Default)]
struct SignIn {
    /// The ID of its request.
    id: u64,
    /// The lines of the client for the present question.
    notes: Vec<String>,
    /// The question without an answer.
    question: Option<Question>,
}

/// The view with the list.
#[derive(Debug, Default)]
struct List {
    mirror: Mirror,
    /// Whether the lines have not changed since the last message to the editor.
    is_current: bool,
}

/// The lines that the window shows.
#[derive(Debug)]
struct Shown {
    view: ViewId,
    lines: Range<usize>,
    is_read: bool,
    changes: u32,
}

/// The chats of the user in the editor.
#[derive(Debug)]
pub struct Chats {
    editor: UnboundedSender<FromPlugin>,
    calls: Rc<Calls>,
    /// The queue of the client, if it is running.
    requests: Option<UnboundedSender<Request>>,
    /// The end of the queue for a client that has to start.
    started: Option<UnboundedReceiver<Request>>,
    /// Whether the user has ended the connection.
    has_ended: bool,
    /// Whether a window uses the plugin.
    is_attached: bool,
    width: usize,
    /// Whether the sign-in starts as soon as the client reports a user without a session.
    needs_sign_in: bool,
    sign_in: Option<SignIn>,
    state: State,
    /// All chats of the user, in the order of the list.
    all: Vec<Chat>,
    waiting: HashMap<u64, Asked>,
    next_call: u64,
    /// The last message of each chat that was reported as read.
    seen: HashMap<ChatId, MessageId>,
    /// The recording that is running or is not sent yet, as the ID of the request that started it.
    recording: Option<u64>,
    /// The chat that gets the next attachment. The form is `None` if it depends on the file.
    attaching: Option<(ChatId, Option<Form>)>,
    /// The message that gets the next reaction.
    reacting: Option<(ChatId, MessageId)>,
    /// The visible messages whose reactions the client requests again.
    watched: Option<(ChatId, Vec<MessageId>)>,
    /// The message that the user wants to delete.
    deleting: Option<(ChatId, MessageId)>,
    /// The list in the editor, if it is open.
    list: Option<List>,
    /// The open chats, and those with a message that is being sent without a window.
    rooms: Vec<Room>,
    next_view: u32,
    shown: Option<Shown>,
    /// The last number and the last warning that the editor has.
    count: u32,
    warning: Option<String>,
    /// The messages that follow the next changes of the views.
    later: Vec<FromPlugin>,
}

impl Chats {
    /// Creates the state without a window. The messages for the editor go to `editor`.
    pub fn new(editor: UnboundedSender<FromPlugin>, calls: Rc<Calls>) -> Self {
        Self {
            editor,
            calls,
            requests: None,
            started: None,
            has_ended: false,
            is_attached: false,
            width: 80,
            needs_sign_in: false,
            sign_in: None,
            state: State::Connecting,
            all: Vec::new(),
            waiting: HashMap::new(),
            next_call: 1,
            seen: HashMap::new(),
            recording: None,
            attaching: None,
            reacting: None,
            deleting: None,
            watched: None,
            list: None,
            rooms: Vec::new(),
            next_view: LIST.0 + 1,
            shown: None,
            count: 0,
            warning: None,
            later: Vec::new(),
        }
    }

    /// Returns the requests for a client that has to start now.
    pub const fn start_client(&mut self) -> Option<UnboundedReceiver<Request>> {
        self.started.take()
    }

    /// Whether the plugin has to end. Without a window, it continues while the user is signed in, and
    /// while it has a message that was not sent.
    pub fn is_over(&self) -> bool {
        let is_signed_in = self.requests.is_some() && self.state != State::SignedOut;
        self.has_ended || !self.is_attached && !is_signed_in && self.rooms.is_empty()
    }

    /// Handles a message of the editor.
    pub fn hear(&mut self, message: ToPlugin) {
        match message {
            ToPlugin::Attached { width, .. } => {
                // Another window can take the place of the first one.
                if self.is_attached {
                    self.leave_window();
                }
                self.is_attached = true;
                self.set_width(width.into());
            }
            ToPlugin::Detached => self.leave_window(),
            ToPlugin::Run { command, place } => self.run(&command, place),
            ToPlugin::Answered { question, answer } => self.receive_answer(question, answer),
            ToPlugin::Shown { view, first, end, is_read, changes } => {
                let lines = first as usize..end as usize;
                self.shown = Some(Shown { view, lines, is_read, changes });
            }
            ToPlugin::Resized { width } => self.set_width(width.into()),
            ToPlugin::Closed { view } => self.close(view),
            _ => {}
        }
        self.finish();
    }

    /// Handles a message of the client.
    pub fn receive(&mut self, message: FromTelegram) {
        match message {
            FromTelegram::Reply(Reply { id, result }) => {
                if let Some(asked) = self.waiting.remove(&id) {
                    self.receive_reply(id, asked, result);
                }
            }
            FromTelegram::Event(event) => self.receive_event(event),
        }
        self.finish();
    }

    /// Records that the client has ended. It has sent the reason before.
    pub fn lose_client(&mut self) {
        (self.requests, self.recording, self.needs_sign_in) = (None, None, false);
        self.end_sign_in();
        let waiting = std::mem::take(&mut self.waiting);
        let warning = self.return_messages(waiting);
        for room in &mut self.rooms {
            room.forget_requests();
        }
        if !matches!(self.state, State::Failed(_)) {
            self.state = State::Failed("The connection to Telegram has ended".into());
        }
        if let State::Failed(reason) = &self.state {
            self.say(warning.unwrap_or_else(|| reason.clone()));
        }
        self.renew();
        self.finish();
    }

    fn tell(&self, message: FromPlugin) {
        let _ = self.editor.send(message);
    }

    fn say(&self, text: impl Into<String>) {
        self.tell(FromPlugin::Say(text.into()));
    }

    /// Sends a request to the client.
    fn call(&mut self, call: Call, asked: Option<Asked>) {
        let id = self.next_call;
        self.next_call += 1;
        if let Some(asked) = asked {
            self.waiting.insert(id, asked);
        }
        if let Some(requests) = &self.requests {
            let _ = requests.send(Request { id, call });
        }
    }

    /// Whether the client is connected to Telegram.
    fn is_online(&self) -> bool {
        self.requests.is_some() && self.state == State::Online
    }

    fn room(&self, chat: ChatId) -> Option<&Room> {
        self.rooms.iter().find(|room| room.id == chat)
    }

    fn change_room(&mut self, chat: ChatId, change: impl FnOnce(&mut Room)) {
        if let Some(room) = self.rooms.iter_mut().find(|room| room.id == chat) {
            change(room);
        }
    }

    /// Closes everything that only a window needs. Messages and files on their way continue.
    fn leave_window(&mut self) {
        self.is_attached = false;
        (self.list, self.shown) = (None, None);
        (self.attaching, self.reacting, self.deleting) = (None, None, None);
        (self.count, self.warning) = (0, None);
        self.needs_sign_in = false;
        self.cancel_sign_in();
        self.later.clear();
        for room in &mut self.rooms {
            room.leave_window();
        }
        self.rooms.retain(Room::is_unfinished);
        self.stop_sound();
    }

    fn set_width(&mut self, width: usize) {
        self.width = width;
        self.renew_list();
        for room in &mut self.rooms {
            room.set_width(width);
        }
    }

    fn close(&mut self, view: ViewId) {
        self.shown.take_if(|shown| shown.view == view);
        if view == LIST {
            self.list = None;
        } else if let Some(index) = self.rooms.iter().position(|room| room.view == view) {
            let mut room = self.rooms.remove(index);
            room.forget_pictures();
            for picture in room.forgotten {
                self.tell(FromPlugin::Forget { picture });
            }
            self.stop_sound();
        }
    }

    fn renew_list(&mut self) {
        if let Some(list) = &mut self.list {
            list.is_current = false;
        }
    }

    /// Records that the status of all views has changed.
    fn renew(&mut self) {
        self.renew_list();
        for room in &mut self.rooms {
            room.is_changed = true;
        }
    }

    /// Returns the state of the connection for the mode line.
    fn status(&self) -> String {
        match self.state {
            State::Connecting if self.requests.is_some() => "Telegram, connecting",
            State::Online if self.requests.is_some() => "Telegram",
            _ => "Telegram, offline",
        }
        .into()
    }

    /// Returns the text of an empty list, or `None` while it is loading.
    fn notice(&self) -> Option<String> {
        Some(match &self.state {
            State::Connecting => return None,
            State::Online => "There are no chats".into(),
            State::Offline(reason) => format!(
                "There is no connection to Telegram.\nThe next attempt is automatic.\n\n{reason}"
            ),
            State::SignedOut => match &self.sign_in {
                Some(sign_in) => format!("Sign in to Telegram\n\n{}", sign_in.notes.join("\n")),
                None => "You are not signed in to Telegram.\nM-x telegram signs in.".into(),
            },
            State::Failed(reason) => format!("{reason}\nM-x telegram connects again"),
        })
    }

    /// Returns the warning for the quit prompt about messages on their way. They continue without a
    /// window, but then nothing shows a problem.
    fn warn(&self) -> Option<String> {
        let is_message = |asked: &&Asked| matches!(asked, Asked::Send { .. });
        match self.waiting.values().filter(is_message).count() {
            0 => None,
            1 => Some("A Telegram message is not sent yet".into()),
            count => Some(format!("{count} Telegram messages are not sent yet")),
        }
    }

    /// Sends the changes to the editor, and requests what the visible lines need.
    fn finish(&mut self) {
        if self.is_attached {
            self.show_changes();
            self.look();
        } else {
            self.rooms.retain(Room::is_unfinished);
        }
    }

    fn show_changes(&mut self) {
        let status = self.status();
        if self.list.as_ref().is_some_and(|list| !list.is_current) {
            self.show_list(status.clone());
        }
        for room in &mut self.rooms {
            if std::mem::take(&mut room.is_changed) {
                let text = std::mem::take(&mut room.returned);
                let view = View {
                    id: room.view,
                    name: room.name.clone(),
                    kind: "telegram-chat".into(),
                    status: status.clone(),
                    is_unfinished: room.is_unfinished(),
                    lines: room.lines(),
                    input: Some(Input { prompt: PROMPT.into(), text }),
                };
                for message in room.mirror.update(view) {
                    let _ = self.editor.send(message);
                }
            }
            // The lines with the picture are no longer visible, or they have another picture now.
            for picture in room.forgotten.drain(..) {
                let _ = self.editor.send(FromPlugin::Forget { picture });
            }
        }
        for message in std::mem::take(&mut self.later) {
            self.tell(message);
        }
        let is_new = |chat: &&Chat| chat.unread > 0 && !chat.is_muted;
        let count = u32::try_from(self.all.iter().filter(is_new).count()).unwrap_or(u32::MAX);
        if self.count != count {
            self.count = count;
            self.tell(FromPlugin::Count(count));
        }
        let warning = self.warn();
        if self.warning != warning {
            self.warning.clone_from(&warning);
            self.tell(FromPlugin::Unfinished(warning));
        }
    }

    fn show_list(&mut self, status: String) {
        let lines = list::lines(&self.all, self.notice().as_deref(), self.width);
        let Some(List { mirror, is_current }) = &mut self.list else { return };
        *is_current = true;
        let had_chats = mirror.view().is_some_and(|view| view.lines.iter().any(has_chat));
        let is_first = !had_chats && lines.iter().any(has_chat);
        let view = View {
            id: LIST,
            name: "*telegram*".into(),
            kind: "telegram".into(),
            status,
            is_unfinished: false,
            lines,
            input: None,
        };
        for message in mirror.update(view) {
            let _ = self.editor.send(message);
        }
        if is_first {
            self.tell(FromPlugin::Go { view: LIST, line: 0, cell: cell(NAME) });
        }
    }

    /// Marks the visible messages as read, and requests the visible pictures. If the first message is
    /// visible, this also requests the messages before it.
    fn look(&mut self) {
        let is_online = self.is_online();
        if self.shown.as_ref().is_none_or(|shown| shown.lines.is_empty()) {
            self.watch(None);
        }
        let Some(Shown { view, lines, is_read, changes }) = &self.shown else { return };
        let (view, lines, is_read, changes) = (*view, lines.clone(), *is_read, *changes);
        let Some(room) = self.rooms.iter_mut().find(|room| room.view == view) else { return };
        // The lines have other numbers now, and the editor sends the new ones.
        if !is_online
            || !room.loaded.has_messages()
            || !room.mirror.is_current(changes)
            || lines.is_empty()
        {
            return;
        }
        let chat = room.id;
        room.limit_pictures(lines.clone());
        for picture in room.forgotten.drain(..) {
            let _ = self.editor.send(FromPlugin::Forget { picture });
        }
        // Messages before the visible ones can be missing, and they are not read.
        let last = room.last_above(lines.end).filter(|_| is_read && room.loaded == Loaded::Newest);
        let before = room.first().filter(|_| lines.start == 0 && !room.is_start);
        let originals = room.request_originals(lines.clone());
        let watched = room.with_reactions(lines.clone());
        let missing = room.missing_pictures(lines);
        for (message, area) in &missing {
            room.request_picture(*message, *area);
        }
        for (message, area) in missing {
            let size = picture::pixels(area.map(cell), picture::SHARPNESS);
            let asked = Asked::Picture { chat, message };
            self.call(Call::Picture { chat, message, size }, Some(asked));
        }
        self.watch(Some((chat, watched)).filter(|(_, messages)| !messages.is_empty()));
        if !originals.is_empty() {
            let asked = Asked::Originals { chat, messages: originals.clone() };
            self.call(Call::Find { chat, messages: originals }, Some(asked));
        }
        if let Some(message) = last.filter(|_| self.unread(chat) > 0)
            && self.seen.get(&chat).is_none_or(|old| message > *old)
        {
            self.seen.insert(chat, message);
            self.call(Call::Seen { chat, message }, None);
        }
        let is_reading = self.waiting.values().any(|asked| {
            matches!(asked, Asked::Newest { chat: other, .. } | Asked::Earlier { chat: other, .. }
                | Asked::Until { chat: other, .. } if *other == chat)
        });
        if let Some(before) = before.filter(|_| !is_reading) {
            let call = Call::Read { chat, before: Some(before) };
            self.call(call, Some(Asked::Earlier { chat, new: 0 }));
        }
    }

    /// Changes the messages whose reactions the client requests again.
    fn watch(&mut self, messages: Option<(ChatId, Vec<MessageId>)>) {
        if self.watched == messages || !self.is_online() {
            return;
        }
        let old = std::mem::replace(&mut self.watched, messages.clone());
        if let Some((chat, messages)) = messages.or(old.map(|(chat, _)| (chat, Vec::new()))) {
            self.call(Call::Watch { chat, messages }, None);
        }
    }

    /// Returns the number of new messages that the list has for a chat.
    fn unread(&self, chat: ChatId) -> usize {
        let chat = self.all.iter().find(|other| other.id == chat);
        chat.map_or(0, |chat| usize::try_from(chat.unread).unwrap_or(usize::MAX))
    }

    fn receive_event(&mut self, event: Event) {
        match event {
            Event::State(state) => self.change_state(state),
            Event::Question(question) => {
                if let Some(sign_in) = &mut self.sign_in {
                    sign_in.question = Some(question);
                    self.ask_for_sign_in();
                }
            }
            Event::Note(note) => {
                if let Some(sign_in) = &mut self.sign_in {
                    sign_in.notes.push(note);
                    self.renew_list();
                }
            }
            Event::Chats(chats) => {
                let chats = chats.into_iter().map(|chat| Chat {
                    name: plain_name(&chat.name),
                    last: chat.last.map(with_plain_names),
                    ..chat
                });
                self.all = chats.collect();
                self.renew_list();
            }
            Event::Message { chat, message } => {
                self.change_room(chat, |room| room.hear(with_plain_names(message)));
            }
            Event::Reactions { chat, message, reactions } => {
                self.change_room(chat, |room| room.react(message, reactions));
            }
            Event::Deleted { chat, messages } => {
                self.change_room(chat, |room| room.delete(&messages));
            }
            Event::Outdated { chat } => {
                self.change_room(chat, Room::outdate);
                self.load_newest(chat);
            }
            Event::Progress { id, done, total } => self.receive_progress(id, done, total),
        }
    }

    fn change_state(&mut self, state: State) {
        self.state = state;
        self.renew();
        match self.state {
            State::Online => {
                self.needs_sign_in = false;
                // The requests without a response are sent again, those for pictures in `look`.
                let open: Vec<_> = self.rooms.iter().map(|room| room.id).collect();
                for chat in open {
                    self.change_room(chat, Room::go_online);
                    self.load_newest(chat);
                }
            }
            State::SignedOut => {
                self.forget_chats();
                self.watched = None;
                if std::mem::take(&mut self.needs_sign_in) {
                    self.sign_in();
                }
            }
            _ => {}
        }
    }

    /// Closes all chats after a sign-out, except the ones with an unsent message.
    fn forget_chats(&mut self) {
        let had_session = !self.all.is_empty();
        self.all.clear();
        self.seen.clear();
        self.recording = None;
        let mut waiting = std::mem::take(&mut self.waiting);
        self.waiting = waiting.extract_if(|_, asked| matches!(asked, Asked::SignOut)).collect();
        let warning = self.return_messages(waiting);
        for room in &mut self.rooms {
            room.forget_messages();
            // The editor keeps a chat with text in its input, too.
            if !room.is_unfinished() {
                self.later.push(FromPlugin::Close { view: room.view });
            }
        }
        if let Some(warning) = warning {
            self.say(warning);
        } else if self.rooms.iter().any(Room::is_unfinished) {
            self.say("You are signed out of Telegram. Unsent messages remain open");
        } else if had_session {
            self.say("You are signed out of Telegram");
        }
    }

    fn receive_reply(&mut self, id: u64, asked: Asked, result: Result<Answer, Problem>) {
        match (asked, result) {
            (Asked::Newest { chat, new }, Ok(Answer::Messages { messages, is_start })) => {
                let messages = messages.into_iter().map(with_plain_names).collect();
                self.change_room(chat, |room| room.receive(messages, is_start));
                self.go_on_to_new(chat, new);
            }
            (Asked::Earlier { chat, new }, Ok(Answer::Messages { messages, is_start })) => {
                let messages = messages.into_iter().map(with_plain_names).collect();
                self.change_room(chat, |room| room.receive_earlier(messages, is_start));
                if new > 0 {
                    self.go_on_to_new(chat, new);
                }
            }
            (
                Asked::Until { chat, message, count },
                Ok(Answer::Messages { messages, is_start }),
            ) => {
                let messages = messages.into_iter().map(with_plain_names).collect();
                self.change_room(chat, |room| room.receive_earlier(messages, is_start));
                self.go_to_message(chat, message, count);
            }
            (Asked::Originals { chat, messages }, Ok(Answer::Found(found))) => {
                let found = found.into_iter().map(with_plain_names).collect();
                self.change_room(chat, |room| room.receive_originals(&messages, Some(found)));
            }
            (Asked::Originals { chat, messages }, Err(Problem::Offline)) => {
                self.change_room(chat, |room| room.receive_originals(&messages, None));
            }
            (Asked::Send { chat, recording }, result) => {
                self.end_sending(chat, id, recording, result);
            }
            (Asked::Picture { chat, message }, result) => {
                self.receive_picture(chat, message, result);
            }
            (Asked::Save { chat } | Asked::Play { chat }, result) => {
                self.change_room(chat, |room| room.end_transfer(id));
                match result {
                    Ok(Answer::Saved { path }) => self.say(format!("Saved {path}")),
                    Ok(_) | Err(Problem::Canceled) => {}
                    Err(problem) => self.say(problem.to_string()),
                }
            }
            // The device has failed, but the recording until then can be sent.
            (Asked::Record { .. }, Ok(Answer::Stopped { reason })) => {
                self.say(format!("{reason}. The recording until then is not lost"));
            }
            // A recording ends when it is sent, or at its maximum length.
            (Asked::Record { chat }, Err(problem)) => {
                self.recording.take_if(|recording| *recording == id);
                self.change_room(chat, |room| room.drop_recording(id));
                if problem != Problem::Canceled {
                    self.say(problem.to_string());
                }
            }
            (Asked::SignIn, result) => {
                self.end_sign_in();
                match result {
                    Ok(_) => self.say("You are signed in to Telegram"),
                    Err(problem) => self.say(problem.to_string()),
                }
            }
            (Asked::SignOut, Ok(_)) => self.say("You are signed out of Telegram"),
            // The next connection repeats these requests, because the chat is not complete.
            (
                Asked::Newest { chat, .. }
                | Asked::Earlier { chat, .. }
                | Asked::Until { chat, .. },
                Err(Problem::Offline),
            ) => self.change_room(chat, Room::outdate),
            (Asked::Newest { chat, .. }, Err(problem)) => {
                self.say(problem.to_string());
                self.change_room(chat, Room::stop_loading);
            }
            (_, Ok(_)) => {}
            (_, Err(problem)) => self.say(problem.to_string()),
        }
    }

    /// Requests the newest messages of an open chat, unless they are complete or already requested.
    fn load_newest(&mut self, chat: ChatId) {
        let is_missing = self.room(chat).is_some_and(|room| room.loaded != Loaded::Newest);
        let is_newest =
            |asked: &Asked| matches!(asked, Asked::Newest { chat: other, .. } if *other == chat);
        if is_missing && !self.waiting.values().any(is_newest) {
            let asked = Asked::Newest { chat, new: self.unread(chat) };
            self.call(Call::Read { chat, before: None }, Some(asked));
            self.change_room(chat, Room::start_loading);
        }
    }

    /// Loads earlier messages until all new ones are loaded, and then shows the first of them.
    fn go_on_to_new(&mut self, chat: ChatId, new: usize) {
        let Some(room) = self.rooms.iter_mut().find(|room| room.id == chat) else { return };
        let is_enough = room.is_start || room.received() >= new.min(MOST_NEW);
        if !is_enough && let Some(before) = room.first() {
            let call = Call::Read { chat, before: Some(before) };
            self.call(call, Some(Asked::Earlier { chat, new }));
        } else if new > 0 {
            room.mark_new(new);
            if let Some(border) = room.border() {
                let line = u32::try_from(border).unwrap_or(u32::MAX);
                self.later.push(FromPlugin::Go { view: room.view, line, cell: 0 });
            }
        }
    }

    /// Moves the cursor to a message. If it is not loaded, this loads earlier ones, and `count` is the
    /// number of those that were requested before.
    fn go_to_message(&mut self, chat: ChatId, message: MessageId, count: usize) {
        let Some(room) = self.room(chat) else { return };
        if let Some((line, cell)) = room.place(message) {
            let line = u32::try_from(line).unwrap_or(u32::MAX);
            self.later.push(FromPlugin::Point { view: room.view, line, cell });
            return;
        }
        let first = room.first().filter(|first| *first > message && !room.is_start);
        let Some(first) = first.filter(|_| !room.is_deleted(message)) else {
            self.say("The original message was deleted");
            return;
        };
        if !self.is_online() {
            self.say(Problem::Offline.to_string());
        } else if count >= MOST_NEW {
            self.say(format!("{count} earlier messages are loaded. RET loads more of them"));
        } else {
            if count == 0 {
                self.say("Loading earlier messages");
            }
            let asked = Asked::Until { chat, message, count: count + PAGE };
            self.call(Call::Read { chat, before: Some(first) }, Some(asked));
        }
    }

    /// Shows the progress of a request, unless its label stays the same.
    fn receive_progress(&mut self, id: u64, done: u64, total: Option<u64>) {
        let (chat, is_voice) = match self.waiting.get(&id) {
            Some(Asked::Play { chat } | Asked::Record { chat }) => (*chat, true),
            Some(Asked::Save { chat } | Asked::Send { chat, .. }) => (*chat, false),
            _ => return,
        };
        let done = if is_voice {
            duration(u32::try_from(done / 1000).unwrap_or(u32::MAX))
        } else {
            short(done)
        };
        self.change_room(chat, |room| {
            if !room.has_progress(id, &done) {
                room.set_progress(id, done, total.map(short));
            }
        });
    }

    fn receive_picture(
        &mut self,
        chat: ChatId,
        message: MessageId,
        result: Result<Answer, Problem>,
    ) {
        let Some(room) = self.rooms.iter_mut().find(|room| room.id == chat) else { return };
        match result {
            Ok(Answer::Picture { size: [width, height], pixels }) => {
                // The lines stay the same, because the area was reserved for the picture.
                if room.receive_picture(message) {
                    let picture = room.picture_id(message);
                    self.tell(FromPlugin::Picture { picture, width, height, pixels });
                }
            }
            Ok(_) | Err(Problem::Offline | Problem::Canceled) => room.lose_picture(message, None),
            Err(problem) => room.lose_picture(message, Some(problem.to_string())),
        }
    }
}

fn has_chat(line: &Line) -> bool {
    line.item.is_some()
}
