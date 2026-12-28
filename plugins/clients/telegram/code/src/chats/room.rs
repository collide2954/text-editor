//! A chat with its loaded messages, and the next message of the user.

use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, HashMap};
use std::ops::Range;
use std::rc::Rc;

use text_editor_interface::chat::{Talk, items_before, line, talk_skeleton};
use text_editor_interface::picture::area;
use text_editor_interface::text::{cut, plain, plain_name};
use text_editor_interface::{Line, Mirror, PictureId, SelectedFile, Strip, Tone, ViewId, cell};

use super::label::{Transfer, file_label, label, sender, summary, words};
use crate::messages::{ChatId, Content, Form, Message, MessageId, Original, Reaction};

/// The maximum width of a picture in cells, and its maximum height in rows.
const LARGEST: [usize; 2] = [48, 16];
/// The maximum number of pictures of a chat in memory.
const MOST_PICTURES: usize = 30;

/// The content of a message of the user besides its text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Extra {
    File {
        file: Rc<SelectedFile>,
        form: Form,
    },
    /// A recording with its length. `id` is the ID of the request that started it.
    Voice {
        id: u64,
        length: String,
    },
}

impl Extra {
    /// Returns the label, with the part that is sent.
    fn label(&self, done: Option<&str>) -> String {
        match self {
            Self::File { file, form } => {
                let kind = if *form == Form::Picture { "Picture" } else { "File" };
                file_label(kind, &plain_name(file.name()), file.size(), done)
            }
            Self::Voice { length, .. } => format!("[Voice {length}]"),
        }
    }
}

/// The older message that the next one belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    /// The next message is a reply to this one.
    Reply(MessageId),
    /// The input has the new text for this message.
    Edit(MessageId),
}

impl Target {
    pub const fn message(self) -> MessageId {
        match self {
            Self::Reply(message) | Self::Edit(message) => message,
        }
    }

    pub fn original(self) -> Option<MessageId> {
        match self {
            Self::Reply(message) => Some(message),
            Self::Edit(_) => None,
        }
    }
}

/// A message that Telegram has not confirmed yet.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Outgoing {
    pub text: String,
    pub extra: Option<Extra>,
    pub target: Option<Target>,
    /// The part of a file that is sent.
    pub done: Option<String>,
}

/// The message that a line belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Item {
    Message(MessageId),
    /// The line that quotes the original of this reply.
    Quote(MessageId),
    /// A message of the user, with the ID of its request.
    Outgoing(u64),
    /// The attachment or the recording of the next message.
    Draft,
    /// The line above the input that names the original or the edited message.
    Target,
}

/// The items of the lines in the view. A number of a message has 32 bits.
const OUTGOING: u64 = 1 << 40;
const DRAFT: u64 = 1 << 41;
const TARGET: u64 = DRAFT + 1;
const QUOTE: u64 = 1 << 42;

impl Item {
    fn number(self) -> u64 {
        match self {
            Self::Message(message) => message.0.cast_unsigned().into(),
            Self::Quote(message) => QUOTE + u64::from(message.0.cast_unsigned()),
            Self::Outgoing(id) => OUTGOING + id,
            Self::Draft => DRAFT,
            Self::Target => TARGET,
        }
    }

    pub fn new(number: u64) -> Self {
        let message = |number| u32::try_from(number).ok().map(|id| MessageId(id.cast_signed()));
        if let Some(message) = message(number) {
            Self::Message(message)
        } else if let Some(message) = number.checked_sub(QUOTE).and_then(message) {
            Self::Quote(message)
        } else if number == DRAFT {
            Self::Draft
        } else if number == TARGET {
            Self::Target
        } else {
            Self::Outgoing(number - OUTGOING)
        }
    }

    /// Returns the message of Telegram that a line belongs to.
    pub const fn message(self) -> Option<MessageId> {
        match self {
            Self::Message(message) | Self::Quote(message) => Some(message),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Loading {
    Requested,
    /// The connection was lost, and the next one repeats the request.
    Offline,
    Done,
    Failed(String),
}

/// The picture of a message.
#[derive(Clone, Debug)]
struct Shown {
    /// Whether the editor has a picture for the message.
    has_pixels: bool,
    /// The area that the picture was requested for.
    area: [usize; 2],
    loading: Loading,
}

/// The original of a reply that is not one of the loaded messages.
#[derive(Clone, Debug)]
enum Found {
    Requested,
    Message(Message),
    Deleted,
}

/// The state of the messages of a chat.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Loaded {
    /// The first messages are still loading.
    Nothing,
    /// The first messages did not load, or there is no session.
    Failed,
    /// Messages can be missing after the loaded ones, until the newest are loaded again.
    Outdated,
    /// The newest messages are loaded, and there is no gap between the messages.
    Newest,
}

/// A chat with the loaded messages.
#[derive(Debug)]
pub struct Room {
    pub id: ChatId,
    pub view: ViewId,
    pub name: String,
    pub mirror: Mirror,
    /// Whether the lines have changed since the last message to the editor.
    pub is_changed: bool,
    /// The text of messages that were not sent while no window was open.
    pub returned: String,
    messages: BTreeMap<MessageId, Message>,
    /// The originals of replies that are not in `messages`.
    originals: HashMap<MessageId, Found>,
    pub loaded: Loaded,
    /// Whether the first message of the chat is loaded.
    pub is_start: bool,
    /// The first message that was new when the chat was opened.
    first_new: Option<MessageId>,
    /// The messages that Telegram has not confirmed yet, by the IDs of their requests.
    sending: BTreeMap<u64, Outgoing>,
    /// The attachment or the recording of the next message.
    draft: Option<Extra>,
    target: Option<Target>,
    pictures: HashMap<MessageId, Shown>,
    /// The pictures that the editor does not need any more.
    pub forgotten: Vec<PictureId>,
    /// The files that are being saved, and the voice message that is playing.
    transfers: HashMap<MessageId, Transfer>,
    /// The lines above the input.
    lines: Vec<Line>,
    /// The first cell after the time and the sender.
    start: u16,
    /// The line before the first new message.
    border: Option<usize>,
    width: usize,
}

impl Loaded {
    /// Whether the messages of the chat have arrived.
    pub const fn has_messages(self) -> bool {
        matches!(self, Self::Outdated | Self::Newest)
    }
}

impl Room {
    pub fn new(id: ChatId, view: ViewId, name: String, width: usize) -> Self {
        let mut room = Self {
            id,
            view,
            name,
            mirror: Mirror::default(),
            is_changed: true,
            returned: String::new(),
            messages: BTreeMap::new(),
            originals: HashMap::new(),
            loaded: Loaded::Nothing,
            is_start: false,
            first_new: None,
            sending: BTreeMap::new(),
            draft: None,
            target: None,
            pictures: HashMap::new(),
            forgotten: Vec::new(),
            transfers: HashMap::new(),
            lines: Vec::new(),
            start: 0,
            border: None,
            width,
        };
        room.arrange();
        room
    }

    /// Replaces the messages with the newest ones.
    pub fn receive(&mut self, messages: Vec<Message>, is_start: bool) {
        // A message that arrived during the request can be newer than the response.
        let last = messages.last().map(|message| message.id);
        self.messages.retain(|id, _| last.is_none_or(|last| *id > last));
        self.loaded = Loaded::Newest;
        self.receive_earlier(messages, is_start);
    }

    /// Records that messages can be missing after the loaded ones.
    pub fn outdate(&mut self) {
        if self.loaded == Loaded::Newest {
            self.loaded = Loaded::Outdated;
        }
    }

    /// Records that the first messages are loading.
    pub fn start_loading(&mut self) {
        if self.loaded == Loaded::Failed {
            self.loaded = Loaded::Nothing;
            self.arrange();
        }
    }

    /// Records that the request for the first messages has failed.
    pub fn stop_loading(&mut self) {
        if self.loaded == Loaded::Nothing {
            self.loaded = Loaded::Failed;
            self.arrange();
        }
    }

    /// Adds the messages before the first one.
    pub fn receive_earlier(&mut self, messages: Vec<Message>, is_start: bool) {
        self.is_start = is_start;
        self.messages.extend(messages.into_iter().map(|message| (message.id, message)));
        self.arrange();
    }

    /// Adds a new message, or replaces an edited one.
    pub fn hear(&mut self, message: Message) {
        if let Some(original) = self.originals.get_mut(&message.id) {
            *original = Found::Message(message.clone());
            self.arrange();
        }
        let first = self.first();
        // An edited message before the loaded ones would leave a gap.
        if self.loaded.has_messages()
            && !self.is_start
            && first.is_some_and(|first| message.id < first)
        {
            return;
        }
        // The new version can have another picture. The old one stays until the response to the next
        // request, which any area larger than 0 causes.
        self.pictures.retain(|id, shown| *id != message.id || shown.has_pixels);
        if let Some(shown) = self.pictures.get_mut(&message.id) {
            shown.area = [0, 0];
        }
        self.messages.insert(message.id, message);
        self.arrange();
    }

    /// Replaces the reactions to a message.
    pub fn react(&mut self, message: MessageId, reactions: Vec<Reaction>) {
        if let Some(message) = self.messages.get_mut(&message) {
            message.reactions = reactions;
            self.arrange();
        }
    }

    pub fn delete(&mut self, messages: &[MessageId]) {
        for id in messages {
            self.messages.remove(id);
            self.originals.insert(*id, Found::Deleted);
            self.forget_picture(*id);
        }
        self.arrange();
    }

    pub fn set_width(&mut self, width: usize) {
        self.width = width;
        self.arrange();
    }

    /// Adds a message that is being sent, with the ID of its request.
    pub fn send(&mut self, id: u64, message: Outgoing) {
        self.sending.insert(id, message);
        self.arrange();
    }

    /// Removes a message that was being sent.
    pub fn end_sending(&mut self, id: u64) -> Option<Outgoing> {
        let message = self.sending.remove(&id);
        self.arrange();
        message
    }

    /// Whether the recording with this ID is the next message.
    pub fn has_recording(&self, id: u64) -> bool {
        matches!(self.draft, Some(Extra::Voice { id: other, .. }) if other == id)
    }

    /// Whether the chat has something that would be lost if the user closed it.
    pub fn is_unfinished(&self) -> bool {
        self.draft.is_some() || !self.sending.is_empty() || !self.returned.is_empty()
    }

    /// Whether a message without a file is being sent.
    pub fn is_sending_text(&self) -> bool {
        self.sending.values().any(|message| message.extra.is_none())
    }

    pub const fn draft(&self) -> Option<&Extra> {
        self.draft.as_ref()
    }

    pub fn set_draft(&mut self, draft: Option<Extra>) {
        self.draft = draft;
        self.arrange();
    }

    pub const fn target(&self) -> Option<Target> {
        self.target
    }

    /// Whether the input has the new text for a message.
    pub const fn is_editing(&self) -> bool {
        matches!(self.target, Some(Target::Edit(_)))
    }

    pub fn set_target(&mut self, target: Option<Target>) {
        self.target = target;
        self.arrange();
    }

    /// Returns the last message of the user that can change.
    pub fn last_own(&self) -> Option<MessageId> {
        self.messages.values().rfind(|message| can_edit(message)).map(|message| message.id)
    }

    /// Returns the last message from another person before `end`, or the last one of the user if there
    /// are no others.
    pub fn last_before(&self, end: Option<MessageId>) -> Option<MessageId> {
        let has_words = |message: &&Message| message.content != Content::Notice;
        let all = self.messages.values().rev().filter(has_words);
        let is_before = |message: &&Message| end.is_none_or(|end| message.id < end);
        let is_all_own = all.clone().all(|message| message.is_own);
        let mut all = all.filter(|message| is_all_own || !message.is_own);
        all.find(is_before).map(|message| message.id)
    }

    /// Removes a recording that has failed.
    pub fn drop_recording(&mut self, id: u64) {
        if self.has_recording(id) {
            self.set_draft(None);
        }
    }

    /// Returns the last file that is being sent.
    pub fn last_file(&self) -> Option<u64> {
        let mut sending = self.sending.iter().rev();
        sending.find(|(_, message)| message.extra.is_some()).map(|(id, _)| *id)
    }

    /// Returns the request that saves the file of a message or plays its voice message.
    pub fn transfer(&self, message: MessageId) -> Option<u64> {
        self.transfers.get(&message).map(|transfer| transfer.id)
    }

    pub fn start_transfer(&mut self, message: MessageId, id: u64) {
        self.transfers.insert(message, Transfer { id, progress: None });
        self.arrange();
    }

    pub fn end_transfer(&mut self, id: u64) {
        self.transfers.retain(|_, transfer| transfer.id != id);
        self.arrange();
    }

    /// Whether the progress of a request is already shown.
    pub fn has_progress(&self, id: u64, done: &str) -> bool {
        let transfer = self.transfers.values().find(|transfer| transfer.id == id);
        let transfer = transfer.and_then(|transfer| transfer.progress.as_ref());
        let sent = self.sending.get(&id).and_then(|message| message.done.as_ref());
        let recorded = match &self.draft {
            Some(Extra::Voice { id: other, length }) if *other == id => Some(length),
            _ => None,
        };
        transfer.map(|(old, _)| old).or(sent).or(recorded).is_some_and(|old| old == done)
    }

    /// Sets the progress of the request with this ID.
    pub fn set_progress(&mut self, id: u64, done: String, total: Option<String>) {
        if let Some(transfer) = self.transfers.values_mut().find(|transfer| transfer.id == id) {
            transfer.progress = Some((done, total));
        } else if let Some(message) = self.sending.get_mut(&id) {
            message.done = Some(done);
        } else if let Some(Extra::Voice { id: other, length }) = &mut self.draft
            && *other == id
        {
            *length = done;
        }
        self.arrange();
    }

    /// Removes the state of all requests after the end of the client, and the recording, which the
    /// client had in its memory. The messages that were being sent remain. The next client loads the
    /// newest messages again.
    pub fn forget_requests(&mut self) {
        self.outdate();
        self.transfers.clear();
        self.pictures.retain(|_, shown| shown.loading == Loading::Done);
        self.originals.retain(|_, found| !matches!(found, Found::Requested));
        self.draft.take_if(|draft| matches!(draft, Extra::Voice { .. }));
        self.arrange();
    }

    /// Removes all messages after a sign-out. The unsent message of the user remains.
    pub fn forget_messages(&mut self) {
        self.messages.clear();
        self.originals.clear();
        self.target = None;
        self.forget_pictures();
        self.first_new = None;
        (self.loaded, self.is_start) = (Loaded::Failed, false);
        self.forget_requests();
    }

    /// Removes what the closed window had, with the attachment that the user did not send.
    pub fn leave_window(&mut self) {
        self.mirror = Mirror::default();
        self.pictures.clear();
        self.forgotten.clear();
        (self.draft, self.target) = (None, None);
        self.arrange();
    }

    pub fn forget_pictures(&mut self) {
        let messages: Vec<_> = self.pictures.keys().copied().collect();
        for message in messages {
            self.forget_picture(message);
        }
    }

    fn forget_picture(&mut self, message: MessageId) {
        if self.pictures.remove(&message).is_some_and(|shown| shown.has_pixels) {
            self.forgotten.push(self.picture_id(message));
        }
    }

    /// Returns the ID of the picture of a message. Another chat can use the same message number.
    pub fn picture_id(&self, message: MessageId) -> PictureId {
        PictureId(u64::from(self.view.0) << 32 | u64::from(message.0.cast_unsigned()))
    }

    /// Returns the visible pictures that are not requested yet, with their areas.
    pub fn missing_pictures(&self, lines: Range<usize>) -> Vec<(MessageId, [usize; 2])> {
        let count = self.lines.len();
        let lines = &self.lines[lines.start.min(count)..lines.end.min(count)];
        let mut missing: Vec<_> = lines
            .iter()
            .filter_map(|line| {
                let (message, strip) = (picture_of(line)?, line.strip?);
                Some((message, [strip.width.into(), strip.height.into()]))
            })
            .filter(|(message, area)| {
                self.pictures.get(message).is_none_or(|shown| {
                    shown.loading == Loading::Done
                        && (0..2).any(|side| shown.area[side] < area[side])
                })
            })
            .collect();
        missing.dedup();
        missing
    }

    /// Requests the originals of the visible replies that are not loaded. This returns each of them
    /// only once.
    pub fn request_originals(&mut self, lines: Range<usize>) -> Vec<MessageId> {
        let count = self.lines.len();
        let lines = &self.lines[lines.start.min(count)..lines.end.min(count)];
        let mut missing = Vec::new();
        for item in lines.iter().filter_map(|line| line.item) {
            let original = match Item::new(item) {
                Item::Quote(reply) => self.original(reply),
                Item::Outgoing(id) => {
                    let target = self.sending.get(&id).and_then(|message| message.target);
                    target.and_then(Target::original)
                }
                Item::Target => self.target.and_then(Target::original),
                _ => None,
            };
            let Some(original) = original else { continue };
            if !self.messages.contains_key(&original)
                && let Entry::Vacant(entry) = self.originals.entry(original)
            {
                entry.insert(Found::Requested);
                missing.push(original);
            }
        }
        missing
    }

    /// Stores the found originals of the requested ones. `None` means that there was no connection.
    pub fn receive_originals(&mut self, requested: &[MessageId], found: Option<Vec<Message>>) {
        let Some(found) = found else {
            self.originals
                .retain(|id, old| !(matches!(old, Found::Requested) && requested.contains(id)));
            return;
        };
        self.originals.extend(requested.iter().map(|id| (*id, Found::Deleted)));
        self.originals.extend(found.into_iter().map(|one| (one.id, Found::Message(one))));
        self.arrange();
    }

    /// Records the request of a picture. The old picture stays until the response.
    pub fn request_picture(&mut self, message: MessageId, area: [usize; 2]) {
        let has_pixels = self.pictures.get(&message).is_some_and(|shown| shown.has_pixels);
        self.pictures.insert(message, Shown { has_pixels, area, loading: Loading::Requested });
    }

    /// Records that a picture has arrived, and returns whether it is still needed.
    pub fn receive_picture(&mut self, message: MessageId) -> bool {
        let Some(shown) = self.pictures.get_mut(&message) else { return false };
        (shown.has_pixels, shown.loading) = (true, Loading::Done);
        true
    }

    /// Removes the pictures with the largest distance from the visible lines if there are too many.
    pub fn limit_pictures(&mut self, visible: Range<usize>) {
        let extra = self.pictures.len().saturating_sub(MOST_PICTURES);
        if extra == 0 {
            return;
        }
        let mut distances = HashMap::new();
        for (index, line) in self.lines.iter().enumerate() {
            if let Some(message) = picture_of(line) {
                let above = visible.start.saturating_sub(index);
                let distance = above.max((index + 1).saturating_sub(visible.end));
                let nearest = distances.entry(message).or_insert(distance);
                *nearest = distance.min(*nearest);
            }
        }
        let loaded = self.pictures.iter().filter(|(_, shown)| shown.loading == Loading::Done);
        let mut far: Vec<_> = loaded
            .map(|(message, _)| (distances.get(message).copied().unwrap_or(usize::MAX), *message))
            .filter(|(distance, _)| *distance > 0)
            .collect();
        far.sort_unstable();
        for (_, message) in far.into_iter().rev().take(extra) {
            self.forget_picture(message);
        }
    }

    /// Records why a picture did not arrive. `None` means that there was no connection.
    pub fn lose_picture(&mut self, message: MessageId, reason: Option<String>) {
        let Some(shown) = self.pictures.get_mut(&message) else { return };
        shown.loading = reason.map_or(Loading::Offline, Loading::Failed);
        self.arrange();
    }

    /// Allows the requests again that failed without a connection.
    pub fn go_online(&mut self) {
        self.pictures.retain(|_, shown| shown.loading != Loading::Offline);
    }

    pub fn first(&self) -> Option<MessageId> {
        self.messages.keys().next().copied()
    }

    /// Returns the original of a reply.
    pub fn original(&self, reply: MessageId) -> Option<MessageId> {
        let original = self.messages.get(&reply).and_then(|reply| reply.original.as_ref());
        original.map(|original| original.id)
    }

    pub fn message(&self, message: MessageId) -> Option<&Message> {
        self.messages.get(&message)
    }

    pub fn is_deleted(&self, message: MessageId) -> bool {
        matches!(self.originals.get(&message), Some(Found::Deleted))
    }

    /// Returns the first line of a message, and its first cell after the time and the sender.
    pub fn place(&self, message: MessageId) -> Option<(usize, u16)> {
        let is_there = |line: &Line| {
            let item = line.item.map(Item::new);
            item == Some(Item::Message(message)) || item == Some(Item::Quote(message))
        };
        Some((self.lines.iter().position(is_there)?, self.start))
    }

    pub fn content(&self, message: MessageId) -> Option<&Content> {
        self.messages.get(&message).map(|message| &message.content)
    }

    /// Returns the number of messages from other people.
    pub fn received(&self) -> usize {
        self.messages.values().filter(|message| !message.is_own).count()
    }

    /// Marks the last messages of other people as new.
    pub fn mark_new(&mut self, count: usize) {
        let others = self.messages.values().rev().filter(|message| !message.is_own);
        self.first_new = others.take(count).last().map(|message| message.id);
        self.arrange();
    }

    /// Returns the line before the first new message.
    pub const fn border(&self) -> Option<usize> {
        self.border
    }

    /// Returns the last message that ends above a line.
    /// Returns the messages of other people with reactions that some lines show.
    pub fn with_reactions(&self, lines: Range<usize>) -> Vec<MessageId> {
        let count = self.lines.len();
        let lines = &self.lines[lines.start.min(count)..lines.end.min(count)];
        let messages = lines.iter().filter_map(|line| Item::new(line.item?).message());
        let messages = messages.filter_map(|message| self.messages.get(&message));
        let mut found: Vec<_> = messages
            .filter(|message| !message.is_own && !message.reactions.is_empty())
            .map(|message| message.id)
            .collect();
        found.dedup();
        found
    }

    pub fn last_above(&self, line: usize) -> Option<MessageId> {
        items_before(&self.lines, line).find_map(|item| match Item::new(item) {
            Item::Message(message) => Some(message),
            _ => None,
        })
    }

    /// Returns the lines above the input.
    pub fn lines(&self) -> Vec<Line> {
        self.lines.clone()
    }

    /// Returns the text of the line that quotes the original of a reply, or `None` while it is loading.
    fn quote(&self, original: &Original) -> Option<String> {
        let found = self.originals.get(&original.id);
        let message = self.messages.get(&original.id).or(match found {
            Some(Found::Message(message)) => Some(message),
            _ => None,
        });
        match message {
            Some(message) if original.quote.is_empty() => Some(summary(message)),
            Some(message) => Some(format!("{}: {}", sender(message), original.quote)),
            None if !original.quote.is_empty() => Some(original.quote.clone()),
            None if matches!(found, Some(Found::Deleted)) => Some("Deleted message".into()),
            None => None,
        }
    }

    /// Returns the lines of a message, with the original of a reply and the reactions.
    fn message_lines(&self, message: &Message, talk: &Talk) -> Vec<Line> {
        let mut lines = self.content_lines(message, talk);
        if message.is_edited {
            talk.note(&mut lines, "(edited)");
        }
        lines.extend(talk.reactions(&message.reactions));
        if let Some(original) = &message.original {
            let item = Some(Item::Quote(message.id).number());
            lines.insert(0, Line { item, ..talk.quote(self.quote(original).as_deref()) });
        }
        lines
    }

    /// Returns the lines for the content and the text of a message.
    fn content_lines(&self, message: &Message, talk: &Talk) -> Vec<Line> {
        if message.content == Content::Notice {
            return talk.text(&format!("{} {}", sender(message), message.text), Tone::Quiet);
        }
        let mut lines = Vec::new();
        let shown = self.pictures.get(&message.id);
        if let Some(Shown { loading: Loading::Failed(reason), .. }) = shown {
            lines = talk.text(&format!("[Picture: {reason}]"), Tone::Quiet);
        } else if let Some(label) = label(&message.content, self.transfers.get(&message.id)) {
            lines = talk.text(&label, Tone::Quiet);
            if let Content::Picture { size } = message.content {
                let [width, height] = area(size, [talk.cells().min(LARGEST[0]), LARGEST[1]]);
                lines.resize(height, Line::default());
                for (line, row) in lines.iter_mut().zip(0..) {
                    line.strip = Some(Strip {
                        picture: self.picture_id(message.id),
                        cell: cell(talk.start()),
                        width: cell(width),
                        height: cell(height),
                        row,
                    });
                }
            }
        }
        if !message.text.is_empty() || lines.is_empty() {
            lines.extend(talk.text(&message.text, Tone::Plain));
        }
        lines
    }

    /// Arranges all messages in lines.
    fn arrange(&mut self) {
        let own = self.sending.first_key_value().map(|_| "You");
        let mut talk = Talk::new(self.messages.values().map(sender).chain(own), self.width);
        (self.border, self.start) = (None, cell(talk.start()));
        for message in self.messages.values() {
            talk.day(&message.time.day);
            if self.first_new == Some(message.id) {
                self.border = Some(talk.mark_new());
            }
            let from = (message.content != Content::Notice).then(|| (sender(message), Tone::Quiet));
            let content = self.message_lines(message, &talk);
            talk.add(Item::Message(message.id).number(), &message.time.clock, from, content);
        }
        for (id, Outgoing { text, extra, target, done }) in &self.sending {
            let label = extra.as_ref().map(|extra| extra.label(done.as_deref()));
            let parts = label.iter().chain(Some(text).filter(|text| !text.is_empty()));
            let parts = parts.flat_map(|text| talk.text(text, Tone::Quiet));
            let original = target.and_then(Target::original);
            let quote = original
                .map(|original| talk.quote(self.quote(&Original::whole(original)).as_deref()));
            let mut content = quote.into_iter().chain(parts).collect();
            if matches!(target, Some(Target::Edit(_))) {
                talk.note(&mut content, "(edit)");
            }
            talk.add(Item::Outgoing(*id).number(), "...", Some(("You", Tone::Quiet)), content);
        }
        let mut lines = talk.into_lines();
        if lines.is_empty() {
            match self.loaded {
                Loaded::Nothing => lines = talk_skeleton(self.width),
                Loaded::Failed => lines.push(line(0, "The messages are not loaded", Tone::Quiet)),
                _ => lines.push(line(0, "No messages yet", Tone::Quiet)),
            }
        }
        if let Some(target) = self.target {
            let text = match target {
                Target::Reply(message) => {
                    format!(
                        "Reply to {}",
                        self.quote(&Original::whole(message)).unwrap_or_default()
                    )
                }
                Target::Edit(message) => {
                    let old = self.messages.get(&message).map(words);
                    format!("Edit: {}", old.unwrap_or_else(|| "Deleted message".into()))
                }
            };
            let text = cut(&plain(&text).replace('\n', " "), self.width.max(1));
            lines.push(Line { item: Some(Item::Target.number()), ..line(0, text, Tone::Plain) });
        }
        if let Some(draft) = &self.draft {
            let text = match draft {
                Extra::File { .. } => format!("Attachment: {}", draft.label(None)),
                Extra::Voice { length, .. } => format!("Recording: {length}"),
            };
            let text = cut(&plain(&text), self.width.max(1));
            lines.push(Line { item: Some(Item::Draft.number()), ..line(0, text, Tone::Plain) });
        }
        self.lines = lines;
        self.is_changed = true;
    }
}

/// Whether the user can change the text of a message.
pub const fn can_edit(message: &Message) -> bool {
    message.is_own && !matches!(message.content, Content::Notice | Content::Other(_))
}

/// Returns the message whose picture a line shows.
fn picture_of(line: &Line) -> Option<MessageId> {
    line.strip.and(line.item).and_then(|item| match Item::new(item) {
        Item::Message(message) => Some(message),
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::messages::{FileKind, Time};

    fn message(id: i32, sender: &str, text: &str) -> Message {
        let time = Time { day: "Friday, 25 December 2026".into(), clock: "18:02".into() };
        let (is_own, content) = (sender.is_empty(), Content::Text);
        Message {
            id: MessageId(id),
            sender: sender.into(),
            is_own,
            time,
            content,
            text: text.into(),
            original: None,
            is_edited: false,
            reactions: Vec::new(),
        }
    }

    fn room(messages: Vec<Message>) -> Room {
        let mut room = Room::new(ChatId(1), ViewId(2), "Anna".into(), 30);
        room.receive(messages, true);
        room
    }

    fn text(room: &Room) -> String {
        let mut text = String::new();
        for row in &room.lines {
            let mut line = String::new();
            for piece in &row.pieces {
                line = format!("{line:width$}{}", piece.text, width = usize::from(piece.cell));
            }
            text.push_str(&line);
            text.push('\n');
        }
        text
    }

    /// Returns the last line of a message.
    fn end_of(room: &Room, message: i32) -> usize {
        (1..=room.lines.len())
            .find(|end| room.last_above(*end) == Some(MessageId(message)))
            .unwrap()
            - 1
    }

    #[test]
    fn a_chat_shows_each_sender_once_in_a_row() {
        let mut room = room(vec![
            message(1, "Anna", "Are you coming tonight?"),
            message(2, "Anna", "Bring a salad"),
            message(3, "", "Yes"),
        ]);
        let wanted = "\
Friday, 25 December 2026
18:02  Anna  Are you coming
             tonight?
18:02        Bring a salad
18:02  You   Yes
";
        assert_eq!(text(&room), wanted);
        room.mark_new(1);
        assert_eq!(room.border(), Some(3));
        assert_eq!(room.last_above(3), Some(MessageId(1)));
        assert_eq!(room.last_above(2), None, "its end is not on the screen");
    }

    #[test]
    fn what_is_no_text_has_a_label() {
        let content = [
            Content::Picture { size: [8, 20] },
            Content::Voice { seconds: 67 },
            Content::Notice,
            Content::File { kind: FileKind::Plain, name: "a.pdf".into(), size: 48_300 },
            Content::File { kind: FileKind::Video, name: String::new(), size: 12_345_678 },
        ];
        let messages = (1..).zip(content).map(|(id, content)| {
            let text = if content == Content::Notice { "joined the group" } else { "" };
            Message { content, ..message(id, "Ben", text) }
        });
        let text = text(&room(messages.collect()));
        let lines: Vec<_> = text.lines().skip(1).collect();
        let wanted = [
            "18:02  Ben  [Picture]",
            "18:02       [Voice 1:07]",
            "18:02       Ben joined the",
            "            group",
            "18:02  Ben  [File a.pdf, 47k]",
            "18:02       [Video, 12M]",
        ];
        assert_eq!(lines, wanted);
    }

    fn reply(id: i32, original: i32, quote: &str) -> Message {
        let original = Some(Original { id: MessageId(original), quote: quote.into() });
        Message { original, ..message(id, "Ben", "Yes") }
    }

    #[test]
    fn a_reply_quotes_its_original() {
        let mut room = room(vec![
            message(3, "Anna", "Are you\ncoming?"),
            reply(4, 3, ""),
            Message { is_edited: true, ..reply(5, 3, "coming") },
            reply(6, 1, ""),
            Message { content: Content::Picture { size: [8, 20] }, ..reply(7, 2, "") },
        ]);
        room.is_start = false;
        let wanted = "\
Friday, 25 December 2026
18:02  Anna  Are you
             coming?
18:02  Ben   > Anna: Are you \u{2026}
             Yes
18:02        > Anna: coming
             Yes (edited)
18:02        [bar]
             Yes
18:02        [bar]
             [Picture]
             Yes
";
        assert_eq!(text(&room), wanted.replace("[bar]", &" ".repeat(17)));
        assert_eq!(room.lines[10].strip.unwrap().cell, 13);
        // Only the originals that are not loaded are requested, and only once.
        assert_eq!(room.request_originals(0..9), [MessageId(1)]);
        assert_eq!(room.request_originals(0..99), [MessageId(2)]);
        assert_eq!(room.request_originals(0..99), []);
        room.receive_originals(&[MessageId(1)], None);
        assert_eq!(room.request_originals(0..99), [MessageId(1)], "there was no connection");
        room.receive_originals(&[MessageId(1), MessageId(2)], Some(vec![message(1, "", "Hi")]));
        let quotes = |room: &Room| [7, 9].map(|line| room.lines[line].pieces[1].text.clone());
        assert_eq!(quotes(&room), ["> You: Hi", "> Deleted message"]);
        room.hear(message(1, "", "Hello"));
        assert_eq!(quotes(&room)[0], "> You: Hello");
        room.delete(&[MessageId(3)]);
        let words = text(&room);
        let quote = words.lines().nth(1).unwrap();
        assert_eq!(quote, "18:02  Ben  > Deleted message");
        assert_eq!(room.place(MessageId(6)), Some((5, 12)));
        assert_eq!(room.place(MessageId(3)), None);
    }

    #[test]
    fn reactions_are_below_the_message() {
        let mut room = room(vec![message(1, "Anna", "Dinner?"), message(2, "Anna", "At 8")]);
        let reaction = |emoji: &str, is_own| Reaction { emoji: emoji.into(), count: 2, is_own };
        room.react(MessageId(1), vec![reaction("a", true), reaction("b", false)]);
        room.react(MessageId(9), vec![reaction("a", true)]);
        let words = text(&room);
        assert_eq!(words.lines().nth(2), Some("             a 2  b 2"));
        assert_eq!(room.last_above(3), Some(MessageId(1)));
        room.react(MessageId(1), Vec::new());
        assert_eq!(room.lines.len(), 3);
    }

    /// Returns a chat with pictures of three rows in all messages.
    fn room_with_pictures(count: i32) -> Room {
        let content = Content::Picture { size: [84, 60] };
        let message = |id| Message { content: content.clone(), ..message(id, "Ben", "") };
        room((1..=count).map(message).collect())
    }

    #[test]
    fn only_the_visible_pictures_are_requested_once() {
        let mut room = room_with_pictures(4);
        assert_eq!(room.lines.len(), 13);
        // The first line is the date, and the picture of the second message is visible in part.
        let missing = [(MessageId(1), [10, 3]), (MessageId(2), [10, 3])];
        assert_eq!(room.missing_pictures(0..5), missing);
        assert_eq!(room.missing_pictures(13..20), []);
        room.request_picture(MessageId(1), [10, 3]);
        assert_eq!(room.missing_pictures(0..4), []);
        room.lose_picture(MessageId(1), None);
        assert_eq!(room.missing_pictures(0..4), [], "there is no connection");
        room.go_online();
        assert_eq!(room.missing_pictures(0..4), missing[..1]);

        room.request_picture(MessageId(1), [10, 3]);
        assert!(room.receive_picture(MessageId(1)));
        assert_eq!(room.missing_pictures(0..4), []);
        let strip = room.lines[1].strip.unwrap();
        assert_eq!((strip.cell, strip.width, strip.height, strip.row), (12, 10, 3, 0));

        // An edited message can have another picture. The old one stays until it is loaded.
        let content = Content::Picture { size: [84, 60] };
        room.hear(Message { content, ..message(1, "Ben", "") });
        assert_eq!(room.missing_pictures(0..4), missing[..1]);
        assert!(room.pictures[&MessageId(1)].has_pixels && room.forgotten.is_empty());
    }

    #[test]
    fn a_damaged_picture_has_a_label_with_the_reason() {
        let mut room = room_with_pictures(2);
        room.request_picture(MessageId(1), [10, 3]);
        room.lose_picture(MessageId(1), Some("damaged".into()));
        assert_eq!(text(&room).lines().nth(1), Some("18:02  Ben  [Picture: damaged]"));
        assert_eq!(room.lines.len(), 5, "no rows are reserved");
        assert_eq!(room.missing_pictures(0..2), []);
    }

    #[test]
    fn the_farthest_pictures_are_removed_from_memory() {
        let mut room = room_with_pictures(40);
        for id in 1..=40 {
            let line = end_of(&room, id);
            room.request_picture(MessageId(id), [10, 3]);
            assert!(room.receive_picture(MessageId(id)));
            room.limit_pictures(line..line + 1);
        }
        assert_eq!(room.pictures.len(), MOST_PICTURES);
        assert_eq!(
            room.forgotten,
            [1, 2, 3, 4, 5, 6, 7, 8, 9, 10].map(|id| room.picture_id(MessageId(id)))
        );
        // Visible pictures stay, also if there are more of them.
        for id in 1..=10 {
            room.request_picture(MessageId(id), [10, 3]);
            assert!(room.receive_picture(MessageId(id)));
            room.limit_pictures(0..room.lines.len());
        }
        assert_eq!(room.pictures.len(), 40);
        room.delete(&[MessageId(1)]);
        assert_eq!(room.forgotten.len(), 11);
        assert!(!room.receive_picture(MessageId(1)));
    }

    #[test]
    fn an_old_message_with_a_new_form_leaves_no_gap() {
        let mut room = Room::new(ChatId(1), ViewId(2), "Anna".into(), 60);
        room.hear(message(7, "Anna", "seven"));
        room.hear(message(2, "Anna", "two"));
        room.receive(vec![message(5, "Anna", "five"), message(6, "Anna", "six")], false);
        room.hear(message(3, "Anna", "three"));
        room.hear(message(6, "Anna", "six again"));
        let words = text(&room);
        let words: Vec<_> = words.lines().skip(1).map(|line| &line[13..]).collect();
        assert_eq!(words, ["five", "six again", "seven"]);
    }

    #[test]
    fn each_item_has_its_own_number() {
        let items = [
            Item::Message(MessageId(1)),
            Item::Message(MessageId(i32::MAX)),
            Item::Quote(MessageId(1)),
            Item::Quote(MessageId(i32::MAX)),
            Item::Outgoing(1),
            Item::Outgoing(1 << 30),
            Item::Draft,
            Item::Target,
        ];
        for item in items {
            assert_eq!(Item::new(item.number()), item);
        }
    }
}
