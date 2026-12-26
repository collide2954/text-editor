//! The views of the client, and its connections, files and passwords, which the editor has.

mod commands;
mod list;
mod room;
mod services;

use std::collections::HashMap;
use std::ops::Range;
use std::time::Duration;

use text_editor_interface::chat::{NAME, cell};
use text_editor_interface::clock::Clock;
use text_editor_interface::{
    FromPlugin, Input as TextInput, Line, Mirror, Place, RequestId, ToPlugin, View, ViewId,
};
use tokio::select;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};
use tokio::time::sleep;

use crate::chat::ChatId;
use crate::client::{Client, Positions};
use crate::interface::{Change, Input, Problem, SendId, State};
use commands::Purpose;
use room::Room;
use services::{Asked, File};

/// The view with the list. The numbers after it are for the chats.
const LIST: ViewId = ViewId(1);
/// The prompt of the input.
const PROMPT: &str = "> ";

/// Runs the plugin until the user ends it, or until it has neither a window nor a connection.
pub async fn run(
    clock: Clock,
    mut messages: UnboundedReceiver<ToPlugin>,
    editor: UnboundedSender<FromPlugin>,
) {
    let mut plugin = Plugin::new(editor, clock);
    while !plugin.is_over() {
        let delay = plugin.delay();
        select! {
            biased;
            message = messages.recv() => {
                let Some(message) = message else { return };
                plugin.hear(message);
                // Many messages in a row must not delay the work of a tick.
                if plugin.delay().is_some_and(|delay| delay.is_zero()) {
                    plugin.tick();
                }
            }
            () = sleep(delay.unwrap_or_default()), if delay.is_some() => plugin.tick(),
        }
    }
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

/// The state of the plugin.
#[derive(Debug)]
pub struct Plugin {
    editor: UnboundedSender<FromPlugin>,
    clock: Clock,
    client: Client,
    /// The file with the networks.
    file: File,
    /// The read positions from their file, until the networks are read too.
    positions: Option<Positions>,
    /// The commands before the networks are read.
    early: Vec<(String, Option<Place>)>,
    waiting: HashMap<RequestId, Asked>,
    next_request: u64,
    /// Whether the user has ended all connections.
    has_ended: bool,
    /// Whether a window uses the plugin.
    is_attached: bool,
    width: usize,
    list: Option<List>,
    /// The open chats, and those with a message that is not sent yet.
    rooms: Vec<Room>,
    next_view: u32,
    shown: Option<Shown>,
    /// The subject of the question in the minibuffer.
    question: Option<Purpose>,
    /// The start of the next day, when the list shows the times of today as dates.
    midnight: i64,
    /// The last number and the last warning that the editor has.
    count: u32,
    warning: Option<String>,
    /// The messages that follow the next changes of the views.
    later: Vec<FromPlugin>,
}

impl Plugin {
    /// Creates the plugin without a window, and requests its files.
    pub fn new(editor: UnboundedSender<FromPlugin>, clock: Clock) -> Self {
        let mut plugin = Self {
            editor,
            midnight: clock.tomorrow(),
            clock,
            client: Client::new(Vec::new(), Positions::new()),
            file: File::Loading,
            positions: None,
            early: Vec::new(),
            waiting: HashMap::new(),
            next_request: 1,
            has_ended: false,
            is_attached: false,
            width: 80,
            list: None,
            rooms: Vec::new(),
            next_view: LIST.0 + 1,
            shown: None,
            question: None,
            count: 0,
            warning: None,
            later: Vec::new(),
        };
        plugin.load();
        plugin
    }

    /// Returns the time until the next [`Plugin::tick`].
    pub fn delay(&self) -> Option<Duration> {
        let now = self.clock.millisecond();
        let midnight = self.list.as_ref().map(|_| self.midnight.saturating_mul(1000));
        let next = self.client.next_tick(now).into_iter().chain(midnight).min()?;
        Some(Duration::from_millis(u64::try_from(next - now).unwrap_or(0)))
    }

    pub fn tick(&mut self) {
        self.client.handle(Input::Tick, self.clock.millisecond());
        if self.clock.now() >= self.midnight {
            self.midnight = self.clock.tomorrow();
            self.renew_list();
        }
        self.finish();
    }

    /// Whether the plugin has to end. Without a window, it continues while a network is connected or
    /// has to be, and while a message was not sent.
    pub fn is_over(&self) -> bool {
        let is_active = |state| {
            matches!(
                state,
                State::Connecting | State::Online | State::Unreachable(_) | State::Waiting { .. }
            )
        };
        let networks = self.client.networks();
        let is_needed = self.is_attached
            || !self.rooms.is_empty()
            || networks.iter().any(|one| is_active(one.state()));
        let is_saving = self.waiting.values().any(Asked::is_needed);
        !is_saving && (self.has_ended || !is_needed)
    }

    /// Handles a message of the editor.
    pub fn hear(&mut self, message: ToPlugin) {
        match message {
            ToPlugin::Attached { zone, width } => {
                // Another window can take the place of the first one.
                if self.is_attached {
                    self.leave_window();
                }
                self.is_attached = true;
                self.clock.set_zone(&zone);
                self.midnight = self.clock.tomorrow();
                self.set_width(width.into());
                self.client.handle(Input::Watched(true), self.clock.millisecond());
            }
            ToPlugin::Detached => {
                self.leave_window();
                self.client.handle(Input::Watched(false), self.clock.millisecond());
            }
            ToPlugin::Run { command, place } => {
                // The user has perhaps corrected the file.
                if command == "irc" && matches!(self.file, File::Wrong(_)) {
                    self.load();
                }
                match self.file {
                    File::Loading => self.early.push((command, place)),
                    _ => self.run(&command, place),
                }
            }
            ToPlugin::Answered { question: _, answer } => self.receive_answer(answer),
            ToPlugin::Shown { view, first, end, is_read, changes } => {
                let lines = first as usize..end as usize;
                self.shown = Some(Shown { view, lines, is_read, changes });
            }
            ToPlugin::Resized { width } => self.set_width(width.into()),
            ToPlugin::Closed { view } => self.close(view),
            ToPlugin::Replied { request, result } => self.receive_reply(request, result),
            ToPlugin::Service(event) => self.receive_event(event),
            // These are for commands in a project and for a search.
            ToPlugin::RunIn { .. } | ToPlugin::Typed { .. } => {}
        }
        self.finish();
    }

    fn tell(&self, message: FromPlugin) {
        let _ = self.editor.send(message);
    }

    fn say(&self, text: impl Into<String>) {
        self.tell(FromPlugin::Say(text.into()));
    }

    fn room(&mut self, chat: ChatId) -> Option<&mut Room> {
        self.rooms.iter_mut().find(|room| room.chat == chat)
    }

    /// Closes everything that only a window needs. Messages on their way continue.
    fn leave_window(&mut self) {
        self.is_attached = false;
        (self.list, self.shown, self.question) = (None, None, None);
        (self.count, self.warning) = (0, None);
        self.later.clear();
        for room in &mut self.rooms {
            room.mirror = Mirror::default();
        }
    }

    fn set_width(&mut self, width: usize) {
        self.width = width;
        self.renew_list();
        for room in &mut self.rooms {
            room.is_current = false;
        }
    }

    fn renew_list(&mut self) {
        if let Some(list) = &mut self.list {
            list.is_current = false;
        }
    }

    fn close(&mut self, view: ViewId) {
        self.shown.take_if(|shown| shown.view == view);
        if view == LIST {
            self.list = None;
        } else if let Some(index) = self.rooms.iter().position(|room| room.view == view) {
            let room = self.rooms.remove(index);
            self.client.close_chat(room.chat);
        }
    }

    /// Opens a chat in the window. Its first unread message becomes the first visible one.
    fn open_room(&mut self, id: ChatId) {
        let Some(chat) = self.client.chat(id) else {
            self.say(Problem::NoChat.to_string());
            return;
        };
        let first = chat.history.first_unread();
        if self.room(id).is_none() {
            let (view, name) = (ViewId(self.next_view), self.name_of(id));
            self.next_view += 1;
            self.rooms.push(Room::new(id, view, name));
        }
        if let Some(room) = self.room(id) {
            let view = room.view;
            (room.first_new, room.goes_to_new, room.is_current) = (first, true, false);
            self.later.push(FromPlugin::Show { view });
        }
    }

    /// Returns the name of the buffer for a chat. It has the name of the network if another network
    /// has the same chat.
    fn name_of(&self, id: ChatId) -> String {
        let networks = self.client.networks();
        let network = self.client.network(id.network).map_or("", |network| network.name());
        let name = self.client.chat(id).map_or("", |chat| chat.name.as_str());
        if name.is_empty() {
            return network.into();
        }
        let chats = networks.iter().flat_map(|network| network.chats());
        let same = chats.filter(|chat| chat.name.to_lowercase() == name.to_lowercase());
        if same.count() > 1 { format!("{name} ({network})") } else { name.into() }
    }

    /// Does what the client needs, and sends the changes to the editor. The visible messages can
    /// cause new requests, such as one for older messages.
    fn finish(&mut self) {
        let mut is_first = true;
        loop {
            let changes = self.serve();
            if changes.is_empty() && !std::mem::take(&mut is_first) {
                return;
            }
            self.apply(changes);
            if self.is_attached {
                self.show_changes();
                self.look();
            } else {
                self.rooms.retain(Room::is_unfinished);
            }
        }
    }

    fn apply(&mut self, changes: Vec<Change>) {
        let mut returned = Vec::new();
        for change in changes {
            match change {
                Change::List => {
                    self.renew_list();
                    for room in &mut self.rooms {
                        room.is_changed = true;
                    }
                }
                Change::Message { chat, .. }
                | Change::Removed { chat, .. }
                | Change::History(chat) => {
                    self.renew_list();
                    self.renew_room(chat);
                }
                Change::Opened(chat) => {
                    if self.is_attached {
                        self.open_room(chat);
                    }
                }
                Change::Gone(chat) => {
                    if let Some(index) = self.rooms.iter().position(|room| room.chat == chat) {
                        let view = self.rooms.remove(index).view;
                        self.later.push(FromPlugin::Close { view });
                    }
                }
                Change::Sent(id) => {
                    for room in &mut self.rooms {
                        room.end_sending(id);
                    }
                }
                Change::NotSent { id, reason, rest, is_unsure } => {
                    returned.push((id, reason, rest, is_unsure));
                }
            }
        }
        // Each text goes before the input, so the first one is the last here.
        for (id, reason, rest, is_unsure) in returned.into_iter().rev() {
            self.return_text(id, &reason, &rest, is_unsure);
        }
    }

    /// Records that a chat has other messages. If the user is not reading it, the first unread one
    /// gets the mark for new messages.
    fn renew_room(&mut self, id: ChatId) {
        let first = self.client.chat(id).and_then(|chat| chat.history.first_unread());
        let shown = self.shown.as_ref().filter(|shown| shown.is_read).map(|shown| shown.view);
        if let Some(room) = self.room(id) {
            room.is_current = false;
            if Some(room.view) != shown && first.is_some() {
                room.first_new = first;
            }
        }
    }

    /// Restores the part of an input that was not sent.
    fn return_text(&mut self, id: SendId, reason: &str, rest: &str, is_unsure: bool) {
        let is_attached = self.is_attached;
        let mut rooms = self.rooms.iter_mut();
        if let Some(room) = rooms.find_map(|room| room.end_sending(id).then_some(room)) {
            if is_attached {
                let (view, old, new) = (room.view, String::new(), format!("{rest}\n"));
                self.later.push(FromPlugin::Edit { view, old, new, cursor: None });
            } else {
                room.returned = format!("{rest}\n{}", room.returned).trim_end().into();
            }
        }
        let advice = if is_unsure { ". Check whether the message was sent" } else { "" };
        self.say(format!("{reason}{advice}"));
    }

    /// Returns the warning for the quit prompt about messages on their way.
    fn warn(&self) -> Option<String> {
        match self.rooms.iter().map(Room::sending).sum() {
            0 => None,
            1 => Some("An IRC message is not sent yet".into()),
            count => Some(format!("{count} IRC messages are not sent yet")),
        }
    }

    fn show_changes(&mut self) {
        self.show_list();
        for room in &mut self.rooms {
            let (Some(chat), Some(network)) =
                (self.client.chat(room.chat), self.client.network(room.chat.network))
            else {
                continue;
            };
            if !room.is_current {
                room.arrange(chat, network.nick(), &self.clock, self.width);
            } else if !std::mem::take(&mut room.is_changed) {
                continue;
            }
            let view = View {
                id: room.view,
                name: room.name.clone(),
                kind: "irc-chat".into(),
                status: room::status(chat, network),
                is_unfinished: room.is_unfinished(),
                lines: room.lines().to_vec(),
                input: Some(TextInput {
                    prompt: PROMPT.into(),
                    text: std::mem::take(&mut room.returned),
                }),
            };
            for message in room.mirror.update(view) {
                let _ = self.editor.send(message);
            }
            if let Some(border) = room.take_border() {
                let (view, line) = (room.view, u32::try_from(border).unwrap_or(u32::MAX));
                self.later.push(FromPlugin::Go { view, line, cell: 0 });
            }
        }
        for message in std::mem::take(&mut self.later) {
            self.tell(message);
        }
        let count = u32::try_from(self.client.news()).unwrap_or(u32::MAX);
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

    fn show_list(&mut self) {
        let Some(List { mirror, is_current }) = &mut self.list else { return };
        if std::mem::replace(is_current, true) {
            return;
        }
        let lines = match &self.file {
            File::Loading => Vec::new(),
            File::Wrong(reason) => {
                list::notice(&format!("{reason}\nM-x irc reads it again"), self.width)
            }
            File::Loaded { .. } => list::lines(&self.client, &self.clock, self.width),
        };
        let has_item = |line: &Line| line.item.is_some();
        let had_items = mirror.view().is_some_and(|view| view.lines.iter().any(has_item));
        let first = lines.iter().position(has_item).filter(|_| !had_items);
        let view = View {
            id: LIST,
            name: "*irc*".into(),
            kind: "irc".into(),
            status: list::status(&self.client),
            is_unfinished: false,
            lines,
            input: None,
        };
        for message in mirror.update(view) {
            let _ = self.editor.send(message);
        }
        if let Some(line) = first {
            let line = u32::try_from(line).unwrap_or(u32::MAX);
            self.later.push(FromPlugin::Go { view: LIST, line, cell: cell(NAME) });
        }
    }

    /// Marks the visible messages as read. If the first message is visible, this also requests the
    /// messages before it.
    fn look(&mut self) {
        let Some(Shown { view, lines, is_read, changes }) = &self.shown else { return };
        let Some(room) = self.rooms.iter().find(|room| room.view == *view) else { return };
        // Otherwise, the lines have other numbers now, and the editor sends the new ones.
        if !room.mirror.is_current(*changes) || lines.is_empty() {
            return;
        }
        let now = self.clock.millisecond();
        let is_unread =
            self.client.chat(room.chat).is_some_and(|chat| chat.history.first_unread().is_some());
        if *is_read
            && is_unread
            && let Some(message) = room.last_before(lines.end)
        {
            self.client.see(room.chat, message, now);
        }
        if lines.start == 0 {
            self.client.load_older(room.chat, now);
        }
    }
}
