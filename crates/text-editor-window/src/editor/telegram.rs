use std::collections::HashMap;

use text_editor_telegram_protocol::{
    Answer, Call, Chat, ChatId, Event, FromTelegram, MessageId, Problem, Reply, Request, State,
    VERSION, chats_with_news,
};
use text_editor_text::{Change, Edit, Lock, Place, Selection, Selections, Text};

use super::prompts::Purpose;
use super::{Editor, Effect};
use crate::command::Command;
use crate::file::File;
use crate::talk::{ChatList, Room, Talk};

/// So many new messages of a chat are read at most when it opens.
const MOST_NEW: usize = 500;

/// What the window does for Telegram.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TelegramJob {
    /// Starts the program. What it says goes to [`Editor::hear_telegram`].
    Start,
    Send(Request),
}

/// What a call to the program was for.
#[derive(Debug)]
enum Asked {
    Hello,
    /// The newest messages of a chat, and then so many new ones before them.
    Newest {
        chat: ChatId,
        new: usize,
    },
    Earlier {
        chat: ChatId,
        new: usize,
    },
    Send {
        chat: ChatId,
        text: String,
    },
    SignOut,
}

/// What the editor knows of Telegram.
#[derive(Debug)]
pub struct Telegram {
    /// What the user writes in a terminal to start the program.
    program: String,
    is_running: bool,
    state: State,
    chats: Vec<Chat>,
    waiting: HashMap<u64, Asked>,
    next_call: u64,
    /// The last message of each chat that the user has seen, as far as the program knows it.
    seen: HashMap<ChatId, MessageId>,
    /// The keys go to the window and not to another program.
    has_focus: bool,
}

impl Default for Telegram {
    fn default() -> Self {
        Self {
            program: "text-editor-telegram".into(),
            is_running: false,
            state: State::Connecting,
            chats: Vec::new(),
            waiting: HashMap::new(),
            next_call: 1,
            seen: HashMap::new(),
            has_focus: true,
        }
    }
}

impl Telegram {
    /// The number of chats with new messages, without the muted ones.
    pub fn news(&self) -> usize {
        chats_with_news(&self.chats)
    }

    /// What the mode line says of the connection.
    fn standing(&self) -> &'static str {
        match self.state {
            State::Connecting if self.is_running => "Telegram, connecting",
            State::Online if self.is_running => "Telegram",
            _ => "Telegram, offline",
        }
    }

    /// What `*chats*` shows without a chat.
    fn notice(&self) -> String {
        match &self.state {
            State::Connecting => "Connecting to Telegram".into(),
            State::Online => "There are no chats".into(),
            State::Offline(reason) => format!(
                "There is no connection to Telegram.\nThe next try comes by itself.\n\n{reason}"
            ),
            State::SignedOut => format!(
                "Nobody is signed in to Telegram on this computer.\n\
                 This command does it in a terminal:\n\
                 \n\
                 {} sign-in\n\
                 \n\
                 After that, M-x telegram lists the chats.",
                quoted(&self.program)
            ),
            State::Failed(reason) => format!("{reason}\nM-x telegram tries it again"),
        }
    }

    fn call(&mut self, call: Call, asked: Option<Asked>) -> Effect {
        let id = self.next_call;
        self.next_call += 1;
        if let Some(asked) = asked {
            self.waiting.insert(id, asked);
        }
        Effect::Telegram(TelegramJob::Send(Request { id, call }))
    }
}

impl Editor {
    /// Sets what the user writes in a terminal to start the program for Telegram.
    pub fn set_telegram_program(&mut self, program: String) {
        self.telegram.program = program;
    }

    /// Notes whether the keys go to the window. Without them, no message counts as read.
    pub const fn set_focus(&mut self, has_focus: bool) {
        self.telegram.has_focus = has_focus;
    }

    /// Shows the list of the chats, and starts the program for it.
    pub(super) fn list_chats(&mut self) -> Vec<Effect> {
        let mut effects = Vec::new();
        if !self.telegram.is_running {
            self.telegram.is_running = true;
            self.telegram.state = State::Connecting;
            self.telegram.waiting.clear();
            effects.push(Effect::Telegram(TelegramJob::Start));
            effects.push(self.telegram.call(Call::Hello { version: VERSION }, Some(Asked::Hello)));
        }
        let index = self.chat_list().unwrap_or_else(|| {
            self.files.push(File::of_talk(Talk::Chats(ChatList::default()), self.size.1));
            self.files.len() - 1
        });
        self.show_talk(index);
        self.renew_list();
        effects
    }

    fn show_talk(&mut self, index: usize) {
        self.in_pane = false;
        self.show(index);
        self.file_mut().follows = true;
    }

    /// Whether the keys go to the list of the chats.
    pub(super) fn in_chats(&self) -> bool {
        !self.in_pane && matches!(self.file().talk.as_deref(), Some(Talk::Chats(_)))
    }

    fn chat_list(&self) -> Option<usize> {
        self.files.iter().position(|file| matches!(file.talk.as_deref(), Some(Talk::Chats(_))))
    }

    fn room(&self, chat: ChatId) -> Option<usize> {
        self.files.iter().position(|file| file.room().is_some_and(|room| room.id == chat))
    }

    fn renew_list(&mut self) {
        let list = ChatList::new(self.telegram.chats.clone(), self.telegram.notice());
        if let Some(index) = self.chat_list() {
            self.files[index].renew_chats(list);
        }
    }

    pub(super) fn standing_of_telegram(&self) -> &'static str {
        self.telegram.standing()
    }

    /// Takes what the program for Telegram says.
    pub fn hear_telegram(&mut self, message: FromTelegram) -> Vec<Effect> {
        match message {
            FromTelegram::Reply(Reply { id, result }) => {
                if let Some(asked) = self.telegram.waiting.remove(&id) {
                    return self.receive_from_telegram(asked, result);
                }
            }
            FromTelegram::Event(Event::State(state)) => return self.change_state(state),
            FromTelegram::Event(Event::Chats(chats)) => {
                self.telegram.chats = chats;
                self.renew_list();
            }
            FromTelegram::Event(Event::Message { chat, message }) => {
                self.change_room(chat, |room| room.hear(message));
            }
            FromTelegram::Event(Event::Deleted { chat, messages }) => {
                self.change_room(chat, |room| room.delete(&messages));
            }
            FromTelegram::Event(Event::Outdated { chat }) => {
                if self.room(chat).is_some() {
                    return vec![self.ask_for_newest(chat)];
                }
            }
        }
        Vec::new()
    }

    fn change_state(&mut self, state: State) -> Vec<Effect> {
        self.telegram.state = state;
        if self.telegram.state == State::SignedOut {
            self.forget_chats();
        }
        self.renew_list();
        if self.telegram.state != State::Online {
            return Vec::new();
        }
        // A question without an answer comes again.
        let rooms = self.files.iter().filter_map(File::room);
        let open: Vec<_> = rooms.filter(|room| !room.is_loaded).map(|room| room.id).collect();
        open.into_iter().map(|chat| self.ask_for_newest(chat)).collect()
    }

    /// Closes all chats, because they belong to somebody who is signed out.
    fn forget_chats(&mut self) {
        self.telegram.chats.clear();
        self.telegram.seen.clear();
        self.telegram.waiting.retain(|_, asked| matches!(asked, Asked::SignOut));
        while let Some(index) = self.files.iter().position(|file| file.room().is_some()) {
            if index == self.current {
                let list = self.chat_list().unwrap_or_else(|| {
                    self.files.push(File::default());
                    self.files.len() - 1
                });
                self.show(list);
            }
            self.files.remove(index);
            self.current -= usize::from(self.current > index);
        }
    }

    /// Notes that the program has ended, with the reason if there was no other one before.
    pub fn lose_telegram(&mut self, reason: &str) {
        self.telegram.is_running = false;
        let waiting = std::mem::take(&mut self.telegram.waiting);
        for asked in waiting.into_values() {
            if let Asked::Send { chat, text } = asked {
                self.return_text(chat, &text);
                self.message = explain(&Problem::Unsure);
            }
        }
        if !matches!(self.telegram.state, State::SignedOut | State::Failed(_)) {
            self.telegram.state = State::Failed(reason.to_owned());
            reason.clone_into(&mut self.message);
        }
        self.renew_list();
    }

    fn receive_from_telegram(
        &mut self,
        asked: Asked,
        result: Result<Answer, Problem>,
    ) -> Vec<Effect> {
        match (asked, result) {
            (Asked::Newest { chat, new }, Ok(Answer::Messages { messages, is_start })) => {
                self.change_room(chat, |room| room.receive(messages, is_start));
                return self.go_on_to_new(chat, new);
            }
            (Asked::Earlier { chat, new }, Ok(Answer::Messages { messages, is_start })) => {
                self.change_room(chat, |room| room.receive_earlier(messages, is_start));
                if new > 0 {
                    return self.go_on_to_new(chat, new);
                }
            }
            (Asked::Send { chat, .. }, Ok(Answer::Sent(message))) => {
                self.change_room(chat, |room| {
                    room.send(None);
                    if let Some(message) = message {
                        room.hear(message);
                    }
                });
            }
            (Asked::Send { chat, text }, Err(problem)) => {
                self.return_text(chat, &text);
                self.message = explain(&problem);
            }
            (Asked::SignOut, Ok(_)) => self.message = "You are signed out of Telegram".into(),
            (Asked::Hello, Err(problem)) => {
                self.telegram.state = State::Failed(explain(&problem));
                self.renew_list();
            }
            // The chat asks again when there is a connection.
            (Asked::Newest { .. } | Asked::Earlier { .. }, Err(Problem::Offline)) | (_, Ok(_)) => {}
            (_, Err(problem)) => self.message = explain(&problem),
        }
        Vec::new()
    }

    /// Reads earlier messages until all new ones are there, and then shows the first of them.
    fn go_on_to_new(&mut self, chat: ChatId, new: usize) -> Vec<Effect> {
        let Some(index) = self.room(chat) else { return Vec::new() };
        let Some(room) = self.files[index].room() else { return Vec::new() };
        let is_enough = room.is_start || room.received() >= new.min(MOST_NEW);
        if !is_enough && let Some(before) = room.first() {
            let asked = Asked::Earlier { chat, new };
            let call = Call::Read { chat, before: Some(before) };
            return vec![self.telegram.call(call, Some(asked))];
        }
        if new > 0 {
            self.files[index].show_new(new);
        }
        Vec::new()
    }

    fn ask_for_newest(&mut self, chat: ChatId) -> Effect {
        let new = self.telegram.chats.iter().find(|other| other.id == chat);
        let new = new.map_or(0, |chat| usize::try_from(chat.unread).unwrap_or(usize::MAX));
        self.telegram.call(Call::Read { chat, before: None }, Some(Asked::Newest { chat, new }))
    }

    fn change_room(&mut self, chat: ChatId, change: impl FnOnce(&mut Room)) {
        if let Some(index) = self.room(chat) {
            self.files[index].change_room(change);
        }
    }

    /// Puts a text that did not arrive back to where the user wrote it.
    fn return_text(&mut self, chat: ChatId, text: &str) {
        let Some(index) = self.room(chat) else { return };
        let file = &mut self.files[index];
        file.change_room(|room| room.send(None));
        let input = file.input();
        let input = if input.is_empty() { text.to_owned() } else { format!("{text}\n{input}") };
        file.write_input(&input);
    }

    /// Runs a command of a buffer of Telegram.
    pub(super) fn run_in_telegram(&mut self, command: Command) -> Vec<Effect> {
        let talk = self.file().talk.as_deref().filter(|_| !self.in_pane);
        match (command, talk) {
            (Command::TelegramOpen, Some(Talk::Chats(list))) => {
                let line = self.document().text().place(self.file().cursor()).line;
                if let Some(chat) = list.chat(line) {
                    return self.open_chat(chat);
                }
                self.message = "No chat is on this line".into();
            }
            (Command::TelegramQuit, Some(_)) => match self.others("").first() {
                Some(&index) => self.show(index),
                None => self.message = "No other file is open".into(),
            },
            (Command::TelegramSend, Some(Talk::Chat(room))) => {
                let (chat, is_sending) = (room.id, room.is_sending());
                return self.send_text(chat, is_sending);
            }
            (Command::TelegramSignOut, _) if self.telegram.is_running => {
                self.ask("Sign out of Telegram? (y/n) ".into(), Purpose::SignOut);
            }
            (Command::TelegramSignOut, _) => {
                self.message = "Telegram does not run. M-x telegram starts it".into();
            }
            _ => self.message = "This command works in the chats of Telegram".into(),
        }
        Vec::new()
    }

    pub(super) fn sign_out(&mut self) -> Vec<Effect> {
        vec![self.telegram.call(Call::SignOut, Some(Asked::SignOut))]
    }

    fn open_chat(&mut self, chat: ChatId) -> Vec<Effect> {
        let known = self.telegram.chats.iter().find(|other| other.id == chat);
        if let Some(index) = self.room(chat) {
            let new = known.map_or(0, |chat| usize::try_from(chat.unread).unwrap_or(usize::MAX));
            self.show_talk(index);
            let is_loaded = self.files[index].room().is_some_and(|room| room.is_loaded);
            return if is_loaded { self.go_on_to_new(chat, new) } else { Vec::new() };
        }
        let name = known.map_or_else(String::new, |chat| chat.name.clone());
        let room = Room::new(chat, name, self.size.1);
        self.files.push(File::of_talk(Talk::Chat(room), self.size.1));
        self.show_talk(self.files.len() - 1);
        vec![self.ask_for_newest(chat)]
    }

    fn send_text(&mut self, chat: ChatId, is_sending: bool) -> Vec<Effect> {
        let text = self.file().input();
        if text.trim().is_empty() {
            self.message = "The message is empty".into();
        } else if is_sending {
            self.message = "The last message is still on its way".into();
        } else if !self.telegram.is_running || self.telegram.state != State::Online {
            self.message = explain(&Problem::Offline);
        } else {
            let file = self.file_mut();
            file.write_input("");
            file.change_room(|room| room.send(Some(text.clone())));
            let call = Call::Send { chat, text: text.clone() };
            return vec![self.telegram.call(call, Some(Asked::Send { chat, text }))];
        }
        Vec::new()
    }

    /// Does what the last screen calls for: it tells Telegram what the user has seen, and reads the
    /// messages before the first one on the screen.
    pub fn after_screen(&mut self) -> Vec<Effect> {
        if !self.telegram.is_running || self.telegram.state != State::Online {
            return Vec::new();
        }
        let file = &self.files[self.current];
        let Some(room) = file.room().filter(|room| room.is_loaded) else { return Vec::new() };
        let chat = room.id;
        let lines = file.view.lines();
        let is_shown = self.telegram.has_focus && !self.in_pane;
        let last = room.last_above(lines.end).filter(|_| is_shown);
        let before = room.first().filter(|_| lines.start == 0 && !room.is_start);
        let is_new = self.telegram.chats.iter().any(|other| other.id == chat && other.unread > 0);
        let mut effects = Vec::new();
        if let Some(message) = last.filter(|_| is_new)
            && self.telegram.seen.get(&chat).is_none_or(|old| message > *old)
        {
            self.telegram.seen.insert(chat, message);
            effects.push(self.telegram.call(Call::Seen { chat, message }, None));
        }
        let mut waiting = self.telegram.waiting.values();
        let is_reading = waiting.any(|asked| {
            matches!(asked, Asked::Newest { chat: other, .. } | Asked::Earlier { chat: other, .. }
                if *other == chat)
        });
        if let Some(before) = before.filter(|_| !is_reading) {
            let call = Call::Read { chat, before: Some(before) };
            effects.push(self.telegram.call(call, Some(Asked::Earlier { chat, new: 0 })));
        }
        effects
    }
}

impl File {
    /// A buffer of Telegram in a window with so many cells.
    fn of_talk(talk: Talk, width: usize) -> Self {
        let mut file = Self::default();
        file.talk = Some(Box::new(talk));
        file.set_width(width);
        match file.talk.as_deref() {
            Some(Talk::Chat(room)) => {
                let text = room.text();
                file.document.load(Text::from(text.as_str()), &Change::default());
                file.guard();
                file.set_cursor(file.document.text().len());
            }
            _ => file.document.set_lock(Lock::All),
        }
        file
    }

    pub fn room(&self) -> Option<&Room> {
        match self.talk.as_deref() {
            Some(Talk::Chat(room)) => Some(room),
            _ => None,
        }
    }

    fn set_cursor(&mut self, position: usize) {
        self.document.select(&Selections::new(vec![Selection::cursor(position)]));
        self.follows = true;
    }

    /// Shows a new list. The cursor stays on its chat, or else on its line.
    fn renew_chats(&mut self, new: ChatList) {
        let line = self.document.text().place(self.cursor()).line;
        let Some(Talk::Chats(list)) = self.talk.as_deref_mut() else { return };
        let line = list.chat(line).and_then(|chat| new.find(chat)).unwrap_or(line);
        *list = new;
        let text = list.text();
        if self.document.text().to_string() != text {
            self.document.load(Text::from(text.as_str()), &Change::default());
        }
        let text = self.document.text();
        let line = line.min(text.line_count() - 1);
        self.set_cursor(text.position(Place { line, column: 0 }));
    }

    /// Where the text of the user begins.
    fn input_start(&self) -> usize {
        let height = self.room().map_or(0, Room::height);
        self.document.text().line_start(height)
    }

    /// Refuses changes of the messages.
    fn guard(&mut self) {
        let start = self.input_start();
        self.document.set_lock(Lock::Before(start));
    }

    /// What the user has written in the chat.
    pub fn input(&self) -> String {
        let text = self.document.text();
        text.slice(self.input_start()..text.len())
    }

    fn write_input(&mut self, input: &str) {
        let start = self.input_start();
        let end = self.document.text().len();
        if let Ok(change) = Change::new(vec![Edit::new(start..end, input)]) {
            self.document.change(&change, None);
        }
        self.set_cursor(self.document.text().len());
    }

    /// Goes to the end of the chat, if the cursor is in its messages.
    pub fn go_to_input(&mut self) {
        let start = self.input_start();
        if self.document.selections().iter().any(|selection| selection.range().start < start) {
            self.set_cursor(self.document.text().len());
        }
    }

    /// Changes the messages. What is on the screen stays there, also when messages come before it.
    pub fn change_room(&mut self, change: impl FnOnce(&mut Room)) {
        let cursor = self.document.text().place(self.cursor());
        let is_shown = self.view.lines().contains(&cursor.line);
        let start = self.input_start();
        let writes = self.cursor() >= start;
        let input = self.input();
        let Some(Talk::Chat(room)) = self.talk.as_deref_mut() else { return };
        let ends = |line| {
            let message = room.message_from(line)?;
            Some((message, room.end_of(message)?))
        };
        let (first, still) = (ends(self.view.top), ends(cursor.line));
        change(room);
        // A line keeps its distance to the end of its message.
        let moved = |line: usize, end: Option<(MessageId, usize)>| {
            let new = end.and_then(|(message, old)| Some((old, room.end_of(message)?)));
            new.map_or(line, |(old, new)| (line + new).saturating_sub(old))
        };
        let top = moved(self.view.top, if is_shown && !writes { still } else { first });
        let line = moved(cursor.line, still);
        let new = room.text();
        let change = difference(&self.document.text().slice(0..start), &new);
        self.document.load(Text::from((new + &input).as_str()), &change);
        self.guard();
        if writes && is_shown {
            self.follows = true;
            return;
        }
        self.view.top = top;
        let selections = self.document.selections();
        if !writes && selections.len() == 1 && selections.primary().is_empty() {
            let position = self.document.text().position(Place { line, ..cursor });
            self.document.select(&Selections::new(vec![Selection::cursor(position)]));
        }
    }

    /// Marks the last messages as new, and shows the first of them. The cursor goes there if not
    /// all of them fit on the screen.
    fn show_new(&mut self, new: usize) {
        self.change_room(|room| room.mark_new(new));
        let Some(room) = self.room() else { return };
        let Some(border) = room.border() else { return };
        if self.document.text().line_count() - border > self.view.rows {
            self.set_cursor(self.document.text().line_start(border));
            self.view.top = border;
        }
    }
}

/// The change from one text to another, without the parts that are the same at both ends.
fn difference(old: &str, new: &str) -> Change {
    let same = old.chars().zip(new.chars()).take_while(|(one, other)| one == other);
    let start = same.count();
    let (length, new_length) = (old.chars().count(), new.chars().count());
    let most = length.min(new_length) - start;
    let same = old.chars().rev().zip(new.chars().rev()).take(most);
    let end = same.take_while(|(one, other)| one == other).count();
    let inserted: String = new.chars().skip(start).take(new_length - start - end).collect();
    Change::new(vec![Edit::new(start..length - end, inserted)]).unwrap_or_default()
}

/// A program as the user writes it in a terminal.
fn quoted(program: &str) -> String {
    match program.contains(' ') {
        true if cfg!(windows) => format!("& \"{program}\""),
        true => format!("\"{program}\""),
        false => program.to_owned(),
    }
}

/// What the user reads about a problem.
fn explain(problem: &Problem) -> String {
    match problem {
        Problem::Version { program } => {
            format!("The program for Telegram speaks version {program}, and the window {VERSION}")
        }
        Problem::NoHello => "The program for Telegram expects a greeting first".into(),
        Problem::UnknownChat => "Telegram does not know this chat".into(),
        Problem::Offline => "There is no connection to Telegram".into(),
        Problem::SignedOut => "Nobody is signed in to Telegram".into(),
        Problem::TooLong => "The message is longer than 4096 characters".into(),
        Problem::Unsure => {
            "Telegram did not answer. Look whether the message has arrived before you send it again"
                .into()
        }
        Problem::Refused(reason) | Problem::System(reason) => reason.clone(),
    }
}
