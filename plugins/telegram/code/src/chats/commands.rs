//! The commands and the answers of the user.

use std::collections::HashMap;
use std::rc::Rc;

use text_editor_interface::text::{cut, plain};
use text_editor_interface::{
    self as interface, FromPlugin, Place, QuestionId, SelectedFile, ViewId,
};
use tokio::sync::mpsc::unbounded_channel;

use super::label::{duration, with_plain_names, words};
use super::list::chat_of;
use super::room::{Extra, Item, Loaded, Outgoing, Room, Target, can_edit};
use super::{Asked, Chats, LIST, List, SignIn, reactions};
use crate::messages::{
    Answer, Call, ChatId, Content, Form, MessageId, Problem, Question, Secret, State,
};

/// The page where a user creates an `api_id`.
const APPS: &str = "https://my.telegram.org/apps";
const NOT_RUNNING: &str = "There is no connection to Telegram. M-x telegram connects";
/// The file extensions of the pictures that Telegram accepts, and the maximum size in bytes.
const PICTURES: [&str; 4] = ["jpg", "jpeg", "png", "webp"];
const LARGEST_PICTURE: u64 = 10_000_000;

const SIGN_IN: QuestionId = QuestionId(1);
const SIGN_OUT: QuestionId = QuestionId(2);
const ATTACH: QuestionId = QuestionId(3);
const REACT: QuestionId = QuestionId(4);
const DELETE: QuestionId = QuestionId(5);
const EDITING: &str = "The edited message is not sent yet. C-c C-k cancels the edit";

/// The maximum length of a quoted message in a question, in cells.
const QUOTED: usize = 30;

impl Chats {
    pub(super) fn run(&mut self, command: &str, place: Option<Place>) {
        match command {
            "telegram" => self.list_chats(),
            "telegram-disconnect" => self.disconnect(),
            "telegram-sign-out" if self.requests.is_none() => self.say(NOT_RUNNING),
            "telegram-sign-out" => {
                let label = "Sign out of Telegram?".into();
                let form = interface::Form::Confirmation;
                self.tell(FromPlugin::Ask { question: SIGN_OUT, label, form });
            }
            command => {
                let Some(place) = place else { return };
                if place.view == LIST {
                    match place.item {
                        Some(item) => self.open_chat(chat_of(item)),
                        None => self.say("There is no chat on this line"),
                    }
                } else if let Some(room) = self.rooms.iter().find(|room| room.view == place.view) {
                    self.run_in_chat(room.id, command, place);
                }
            }
        }
    }

    pub(super) fn receive_answer(&mut self, id: QuestionId, answer: Option<interface::Answer>) {
        match (id, answer) {
            (SIGN_IN, None) => self.cancel_sign_in(),
            (SIGN_IN, Some(interface::Answer::Text(text) | interface::Answer::Hidden(text))) => {
                self.answer_sign_in(text);
            }
            (SIGN_OUT, Some(interface::Answer::Confirmed(true))) => {
                self.call(Call::SignOut, Some(Asked::SignOut));
            }
            (ATTACH, Some(interface::Answer::File(file))) => {
                let file = SelectedFile::new(Rc::clone(&self.calls), file);
                if let Some((chat, form)) = self.attaching.take() {
                    self.attach(chat, form, file);
                }
            }
            (ATTACH, _) => self.attaching = None,
            (DELETE, answer) => {
                let message = self.deleting.take();
                if let Some((chat, message)) = message
                    && answer == Some(interface::Answer::Confirmed(true))
                {
                    self.call(Call::Delete { chat, message }, Some(Asked::Change));
                }
            }
            (REACT, answer) => {
                let message = self.reacting.take();
                if let Some(((chat, message), interface::Answer::Text(name))) = message.zip(answer)
                {
                    self.react(chat, message, &name);
                }
            }
            _ => {}
        }
    }

    /// Shows the list of chats. This starts the client if it is not running, and the sign-in if the
    /// user is not signed in.
    fn list_chats(&mut self) {
        if self.requests.is_none() {
            let (requests, queue) = unbounded_channel();
            (self.requests, self.started) = (Some(requests), Some(queue));
            self.state = State::Connecting;
            self.needs_sign_in = true;
            self.renew();
        } else if self.state == State::SignedOut {
            self.sign_in();
        }
        if self.list.is_none() {
            self.list = Some(List::default());
        }
        self.later.push(FromPlugin::Show { view: LIST });
    }

    /// Ends the plugin, whose connection otherwise stays when the window closes.
    fn disconnect(&mut self) {
        if self.requests.is_none() {
            self.say(NOT_RUNNING);
        } else if let Some(warning) = self.warn() {
            self.say(warning);
        } else {
            self.has_ended = true;
        }
    }

    /// Starts the sign-in, or shows its question again if it is already in progress.
    pub(super) fn sign_in(&mut self) {
        if self.sign_in.is_some() {
            self.ask_for_sign_in();
            return;
        }
        self.sign_in = Some(SignIn { id: self.next_call, ..SignIn::default() });
        self.renew_list();
        self.call(Call::SignIn, Some(Asked::SignIn));
    }

    pub(super) fn ask_for_sign_in(&self) {
        let question = self.sign_in.as_ref().and_then(|sign_in| sign_in.question.as_ref());
        let Some(question) = question else { return };
        let form = if question.is_hidden() {
            interface::Form::Hidden
        } else {
            interface::Form::Text { initial: String::new() }
        };
        self.tell(FromPlugin::Ask { question: SIGN_IN, label: question.text(), form });
    }

    fn answer_sign_in(&mut self, answer: String) {
        let Some(sign_in) = &mut self.sign_in else { return };
        if answer.is_empty() {
            if sign_in.question == Some(Question::ApiId) {
                self.tell(FromPlugin::Browse(APPS.into()));
            }
            self.ask_for_sign_in();
            return;
        }
        // The lines for the `api_id` are also for the `api_hash`.
        if sign_in.question.take() != Some(Question::ApiId) {
            sign_in.notes.clear();
        }
        self.renew_list();
        self.say("Waiting for Telegram");
        self.call(Call::Answer { text: Secret(answer) }, None);
    }

    pub(super) fn cancel_sign_in(&mut self) {
        if let Some(id) = self.sign_in.as_ref().map(|sign_in| sign_in.id) {
            self.waiting.remove(&id);
            self.call(Call::Cancel { id }, None);
            self.end_sign_in();
        }
    }

    pub(super) fn end_sign_in(&mut self) {
        if self.sign_in.take().is_some() {
            self.renew_list();
            self.tell(FromPlugin::Withdraw { question: SIGN_IN });
        }
    }

    fn open_chat(&mut self, chat: ChatId) {
        if self.room(chat).is_none() {
            let known = self.all.iter().find(|other| other.id == chat);
            let name = known.map_or_else(String::new, |chat| chat.name.clone());
            let view = ViewId(self.next_view);
            self.next_view += 1;
            self.rooms.push(Room::new(chat, view, name, self.width));
        }
        let Some(room) = self.room(chat) else { return };
        let is_complete = room.loaded == Loaded::Newest;
        self.later.push(FromPlugin::Show { view: room.view });
        if is_complete {
            self.go_on_to_new(chat, self.unread(chat));
        } else {
            self.load_newest(chat);
        }
    }

    fn run_in_chat(&mut self, chat: ChatId, command: &str, place: Place) {
        match command {
            // The cursor is in the input.
            "telegram-open" if place.cursor.is_some() => self.send_message(chat, place.input),
            "telegram-open" => self.open_message(chat, place.item.map(Item::new)),
            "telegram-send" => self.send_message(chat, place.input),
            "telegram-attach" => self.ask_for_attachment(chat, None),
            "telegram-attach-file" => self.ask_for_attachment(chat, Some(Form::File)),
            "telegram-record" => self.record(chat),
            "telegram-reply" => self.reply(chat, &place),
            "telegram-react" => self.ask_for_reaction(chat, place.item.map(Item::new)),
            "telegram-edit" => self.edit(chat, &place),
            "telegram-delete" => self.ask_for_deletion(chat, place.item.map(Item::new)),
            "telegram-cancel" => self.cancel_in_chat(chat, place),
            _ => {}
        }
    }

    /// Saves the file of a message, plays its voice message, or goes to the original of a reply. For a
    /// voice message that is playing, this stops the playback.
    fn open_message(&mut self, chat: ChatId, item: Option<Item>) {
        let Some(room) = self.room(chat) else { return };
        let has_file = |message| {
            let content = room.content(message);
            matches!(
                content,
                Some(Content::Picture { .. } | Content::File { .. } | Content::Voice { .. })
            )
        };
        let original = match item {
            Some(Item::Quote(message)) => room.original(message),
            Some(Item::Message(message)) if !has_file(message) => room.original(message),
            _ => None,
        };
        if let Some(original) = original {
            self.go_to_message(chat, original, 0);
            return;
        }
        let content = match item {
            Some(Item::Message(message)) => room.content(message).map(|content| (message, content)),
            _ => None,
        };
        let (message, call, asked) = match content {
            Some((message, Content::Picture { .. } | Content::File { .. })) => {
                (message, Call::Save { chat, message }, Asked::Save { chat })
            }
            Some((message, Content::Voice { .. })) => {
                if let Some(id) = room.transfer(message) {
                    self.call(Call::Cancel { id }, None);
                    return;
                }
                (message, Call::Play { chat, message }, Asked::Play { chat })
            }
            _ => {
                self.say("There is no file, voice message or reply on this line");
                return;
            }
        };
        if room.transfer(message).is_some() {
            self.say("The file is already being saved");
        } else if !self.is_online() {
            self.say(Problem::Offline.to_string());
        } else {
            let id = self.next_call;
            self.change_room(chat, |room| room.start_transfer(message, id));
            self.call(call, Some(asked));
        }
    }

    fn ask_for_attachment(&mut self, chat: ChatId, form: Option<Form>) {
        if self.room(chat).is_some_and(Room::is_editing) {
            self.say(EDITING);
            return;
        }
        if let Some(reason) = self.explain_recording() {
            self.say(reason);
            return;
        }
        let label = if form.is_some() { "Attach unchanged file: " } else { "Attach file: " };
        self.attaching = Some((chat, form));
        let (label, form) = (label.into(), interface::Form::File);
        self.tell(FromPlugin::Ask { question: ATTACH, label, form });
    }

    /// Returns where the recording is that is not sent yet. The client has only one.
    fn explain_recording(&self) -> Option<String> {
        let id = self.recording?;
        let room = self.rooms.iter().find(|room| room.has_recording(id));
        Some(room.map_or_else(
            || "The last voice message is not sent yet".into(),
            |room| format!("The recording in {} is not sent yet", room.name),
        ))
    }

    /// Adds a file to the next message of a chat. Without a form, a picture is sent as a picture.
    fn attach(&mut self, chat: ChatId, form: Option<Form>, file: SelectedFile) {
        if file.size() == 0 {
            self.say("The file is empty");
            return;
        }
        let extension = file.name().rsplit_once('.').map(|(_, extension)| extension.to_lowercase());
        let is_picture = file.size() <= LARGEST_PICTURE
            && extension.is_some_and(|extension| PICTURES.contains(&extension.as_str()));
        let form = form.unwrap_or(if is_picture { Form::Picture } else { Form::File });
        self.change_room(chat, |room| {
            if !matches!(room.draft(), Some(Extra::Voice { .. })) {
                room.set_draft(Some(Extra::File { file: Rc::new(file), form }));
            }
        });
    }

    fn record(&mut self, chat: ChatId) {
        if self.room(chat).is_some_and(Room::is_editing) {
            self.say(EDITING);
        } else if let Some(reason) = self.explain_recording() {
            self.say(reason);
        } else if self.room(chat).is_some_and(|room| room.draft().is_some()) {
            self.say("The attachment is not sent yet");
        } else if self.requests.is_none() {
            self.say(NOT_RUNNING);
        } else {
            let id = self.next_call;
            self.recording = Some(id);
            let recording = Extra::Voice { id, length: duration(0) };
            self.change_room(chat, |room| room.set_draft(Some(recording)));
            self.call(Call::Record, Some(Asked::Record { chat }));
        }
    }

    /// Makes the next message a reply to the message at the cursor. In the input, this is the last
    /// message of another person, and each repetition goes to the one before it.
    fn reply(&mut self, chat: ChatId, place: &Place) {
        let Some(room) = self.room(chat) else { return };
        if room.is_editing() {
            self.say(EDITING);
            return;
        }
        let target = match place.item.map(Item::new) {
            None | Some(Item::Draft | Item::Target) => {
                let old = room.target().map(Target::message);
                room.last_before(old).or(old)
            }
            Some(item) => {
                let message = item.message();
                message.filter(|message| room.content(*message) != Some(&Content::Notice))
            }
        };
        if target.is_none() {
            self.say("There is no message to reply to");
            return;
        }
        let view = room.view;
        self.change_room(chat, |room| room.set_target(target.map(Target::Reply)));
        self.go_to_input(view, place);
    }

    /// Moves the text of a message of the user to the input. This is the message at the cursor, or in
    /// the input the last one.
    fn edit(&mut self, chat: ChatId, place: &Place) {
        let Some(room) = self.room(chat) else { return };
        let message = match place.item.map(Item::new) {
            None | Some(Item::Draft | Item::Target) => room.last_own(),
            Some(item) => item.message(),
        };
        let message = message.and_then(|message| room.message(message));
        let old = place.input.clone().unwrap_or_default();
        if room.is_editing() {
            self.say(EDITING);
        } else if room.draft().is_some() {
            self.say("The attachment or the recording is not sent yet");
        } else if !old.trim().is_empty() {
            self.say("The input is not empty");
        } else if let Some(message) = message.filter(|message| can_edit(message)) {
            let (view, id, new) = (room.view, message.id, message.text.clone());
            let cursor = Some(u32::try_from(new.len()).unwrap_or(u32::MAX));
            self.change_room(chat, |room| room.set_target(Some(Target::Edit(id))));
            self.later.push(FromPlugin::Edit { view, old, new, cursor });
        } else {
            self.say("You can change only your own messages");
        }
    }

    /// Asks before the deletion of the message at the cursor, which is for all people in the chat.
    fn ask_for_deletion(&mut self, chat: ChatId, item: Option<Item>) {
        let Some(room) = self.room(chat) else { return };
        let message = item.and_then(Item::message).and_then(|message| room.message(message));
        let own = message.filter(|one| one.is_own && one.content != Content::Notice);
        let Some(message) = own else {
            self.say("There is no message of yours on this line");
            return;
        };
        if !self.is_online() {
            self.say(Problem::Offline.to_string());
            return;
        }
        let words = cut(&plain(&words(message)), QUOTED);
        let label = format!("Delete \"{words}\" for everyone in this chat?");
        self.deleting = Some((chat, message.id));
        let form = interface::Form::Confirmation;
        self.tell(FromPlugin::Ask { question: DELETE, label, form });
    }

    /// Opens the prompt for the reaction to the message at the cursor, or in the input to the last one of
    /// another person.
    fn ask_for_reaction(&mut self, chat: ChatId, item: Option<Item>) {
        let Some(room) = self.room(chat) else { return };
        let message = match item {
            None | Some(Item::Draft) => room.last_before(None),
            Some(Item::Target) => room.target().map(Target::message),
            Some(item) => item.message(),
        };
        let message = message.and_then(|message| room.message(message));
        let Some(message) = message.filter(|message| message.content != Content::Notice) else {
            self.say("There is no message to react to");
            return;
        };
        if !self.is_online() {
            self.say(Problem::Offline.to_string());
            return;
        }
        let label = format!("React to \"{}\": ", cut(&plain(&words(message)), QUOTED));
        let form = interface::Form::Choice { choices: reactions::choices(&message.reactions) };
        self.reacting = Some((chat, message.id));
        self.tell(FromPlugin::Ask { question: REACT, label, form });
    }

    /// Sends a reaction. If the user already has the same one, this removes it.
    fn react(&mut self, chat: ChatId, message: MessageId, name: &str) {
        let Some(emoji) = reactions::emoji(name) else { return };
        let present = self.room(chat).and_then(|room| room.message(message));
        let mut present = present.iter().flat_map(|message| &message.reactions);
        let is_same = present.any(|reaction| reaction.is_own && reaction.emoji == emoji);
        let emoji = (!is_same).then(|| emoji.to_owned());
        self.call(Call::React { chat, message, emoji }, Some(Asked::Change));
    }

    /// Moves the cursor from the messages to the end of the input.
    fn go_to_input(&mut self, view: ViewId, place: &Place) {
        if place.cursor.is_none() {
            let old = place.input.clone().unwrap_or_default();
            let cursor = Some(u32::try_from(old.len()).unwrap_or(u32::MAX));
            self.later.push(FromPlugin::Edit { view, new: old.clone(), old, cursor });
        }
    }

    /// Cancels the transfer at the cursor, or else discards the attachment or the recording, or else
    /// the reply or the edit, or else cancels the last file that is being sent.
    fn cancel_in_chat(&mut self, chat: ChatId, place: Place) {
        let Some(room) = self.room(chat) else { return };
        let item = place.item.map(Item::new);
        let is_reply = item == Some(Item::Target) || room.draft().is_none();
        let here = match item {
            Some(Item::Message(message)) => room.transfer(message),
            Some(Item::Outgoing(id)) => Some(id),
            _ => None,
        };
        let id = match (here, room.draft()) {
            (Some(id), _) => Some(id),
            (None, _) if is_reply && room.target().is_some() => {
                if room.is_editing() {
                    let (view, old) = (room.view, place.input.unwrap_or_default());
                    self.tell(FromPlugin::Edit { view, old, new: String::new(), cursor: Some(0) });
                }
                self.change_room(chat, |room| room.set_target(None));
                return;
            }
            (None, Some(draft)) => {
                let recording = match draft {
                    Extra::Voice { id, .. } => Some(*id),
                    Extra::File { .. } => None,
                };
                self.recording.take_if(|id| recording == Some(*id));
                self.change_room(chat, |room| room.set_draft(None));
                recording
            }
            (None, None) => {
                let last = room.last_file();
                if last.is_none() {
                    self.say("There is no reply, attachment, recording or transfer");
                }
                last
            }
        };
        if let Some(id) = id {
            self.call(Call::Cancel { id }, None);
        }
    }

    /// Cancels the playback of a chat that was closed, and a recording that is in no chat.
    pub(super) fn stop_sound(&mut self) {
        let is_open = |chat: &ChatId| self.is_attached && self.room(*chat).is_some();
        let waiting = self.waiting.iter();
        let mut old: Vec<_> = waiting
            .filter(|(_, asked)| matches!(asked, Asked::Play { chat } if !is_open(chat)))
            .map(|(id, _)| *id)
            .collect();
        if let Some(id) = self.recording {
            let is_sent = |asked: &Asked| matches!(asked, Asked::Send { recording: Some(other), .. } if *other == id);
            let is_sent = self.waiting.values().any(is_sent);
            if !is_sent && !self.rooms.iter().any(|room| room.has_recording(id)) {
                self.recording = None;
                old.push(id);
            }
        }
        for id in old {
            self.call(Call::Cancel { id }, None);
        }
    }

    /// Sends the recording of a chat, or else its input with the attachment.
    fn send_message(&mut self, chat: ChatId, input: Option<String>) {
        let Some(room) = self.room(chat) else { return };
        let draft = room.draft().cloned();
        let recording = match draft {
            Some(Extra::Voice { id, .. }) => Some(id),
            _ => None,
        };
        let text = input.filter(|_| recording.is_none()).unwrap_or_default();
        if draft.is_none() && text.trim().is_empty() {
            self.say("The message is empty");
        } else if draft.is_none() && room.is_sending_text() {
            self.say("The last message is not sent yet");
        } else if !self.is_online() {
            self.say(Problem::Offline.to_string());
        } else {
            if recording.is_none() {
                let (view, old) = (room.view, text.clone());
                self.tell(FromPlugin::Edit { view, old, new: String::new(), cursor: Some(0) });
            }
            let target = room.target();
            let original = target.and_then(Target::original);
            let call = match draft.clone() {
                None if let Some(Target::Edit(message)) = target => {
                    Call::Edit { chat, message, text: text.clone() }
                }
                None => Call::Send { chat, text: text.clone(), original },
                Some(Extra::File { file, form }) => {
                    Call::SendFile { chat, file, form, text: text.clone(), original }
                }
                Some(Extra::Voice { id, .. }) => Call::SendVoice { chat, recording: id, original },
            };
            let id = self.next_call;
            self.change_room(chat, |room| {
                room.set_draft(None);
                room.set_target(None);
                room.send(id, Outgoing { text, extra: draft, target, done: None });
            });
            self.call(call, Some(Asked::Send { chat, recording }));
        }
    }

    /// Handles the response to a message of the user.
    pub(super) fn end_sending(
        &mut self,
        chat: ChatId,
        id: u64,
        recording: Option<u64>,
        result: Result<Answer, Problem>,
    ) {
        match result {
            Ok(answer) => {
                self.change_room(chat, |room| {
                    room.end_sending(id);
                    if let Answer::Sent(Some(message)) = answer {
                        room.hear(with_plain_names(message));
                    }
                });
                self.recording.take_if(|other| Some(*other) == recording);
            }
            Err(problem) => {
                let reason = (problem != Problem::Canceled).then(|| problem.to_string());
                if let Some(text) = self.return_message(chat, id, reason) {
                    self.say(text);
                }
                // The chat can be closed.
                self.stop_sound();
            }
        }
    }

    /// Restores the messages whose requests will not get a response. Returns a warning if there were
    /// any.
    pub(super) fn return_messages(&mut self, waiting: HashMap<u64, Asked>) -> Option<String> {
        let sent = waiting.into_iter().filter_map(|(id, asked)| match asked {
            Asked::Send { chat, .. } => Some((id, chat)),
            _ => None,
        });
        let mut sent: Vec<_> = sent.collect();
        // Each message is added before the input, so the first one is the last here.
        sent.sort_unstable_by(|one, other| other.cmp(one));
        let mut text = None;
        for (id, chat) in sent {
            text = Some(text.unwrap_or_else(|| Problem::Unsure.to_string()));
            text = self.return_message(chat, id, text);
        }
        text
    }

    /// Restores the input and the attachment after a message was not sent. Returns the reason, with
    /// the name of an attachment that does not fit because there is another one.
    fn return_message(
        &mut self,
        chat: ChatId,
        id: u64,
        mut reason: Option<String>,
    ) -> Option<String> {
        let is_attached = self.is_attached;
        let recording = self.recording;
        let Some(room) = self.rooms.iter_mut().find(|room| room.id == chat) else { return reason };
        let Some(sent) = room.end_sending(id) else { return reason };
        let Outgoing { text, extra, target, .. } = sent;
        if room.target().is_none() {
            room.set_target(target);
        }
        let extra = extra.filter(|extra| match extra {
            Extra::File { .. } => true,
            Extra::Voice { id, .. } => recording == Some(*id),
        });
        if let Some(extra) = extra {
            if room.draft().is_none() {
                room.set_draft(Some(extra));
            } else if let Extra::File { file, .. } = extra {
                let name = format!("{} was not sent", file.name());
                reason = Some(reason.map_or(name.clone(), |reason| format!("{name}. {reason}")));
            }
        }
        if !text.is_empty() {
            let view = room.view;
            if is_attached {
                let (old, new) = (String::new(), format!("{text}\n"));
                self.tell(FromPlugin::Edit { view, old, new, cursor: None });
            } else if room.returned.is_empty() {
                room.returned = text;
            } else {
                room.returned = format!("{text}\n{}", room.returned);
            }
        }
        reason
    }
}
