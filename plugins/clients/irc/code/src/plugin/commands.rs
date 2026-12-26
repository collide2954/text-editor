//! The commands and the answers of the user.

use text_editor_interface::{Answer, Form, FromPlugin, Place, QuestionId};

use super::services::File;
use super::{LIST, List, Plugin, list, room};
use crate::chat::{ChatId, NetworkId};
use crate::client::NetworkView;
use crate::interface::{Problem, State};
use crate::settings::Fingerprint;
use crate::setup::Setup;

/// There is at most one question at the same time.
const QUESTION: QuestionId = QuestionId(1);

/// The subject of a question.
#[derive(Debug)]
pub(super) enum Purpose {
    /// The setup of a new network, or of a known one.
    Setup(Box<Setup>, Option<NetworkId>),
    /// The name of a channel or a person.
    Open(NetworkId),
    Remove(NetworkId),
    Trust(NetworkId, Fingerprint),
}

impl Plugin {
    pub(super) fn run(&mut self, command: &str, place: Option<Place>) {
        match command {
            "irc" => self.list_networks(),
            "irc-disconnect" => self.end(),
            _ => {
                let Some(place) = place else { return };
                if place.view == LIST {
                    self.run_in_list(command, place.item.map(list::chat_of));
                } else if let Some(room) = self.rooms.iter().find(|room| room.view == place.view) {
                    let chat = room.chat;
                    match command {
                        "irc-send" => self.send(chat, place),
                        "irc-complete" => self.complete(chat, place),
                        _ => {}
                    }
                } else {
                    self.say(Problem::NoChat.to_string());
                }
            }
        }
    }

    /// Shows the list. Without a network, this starts the setup of the first one.
    fn list_networks(&mut self) {
        if std::mem::take(&mut self.has_ended) {
            self.client.connect_all(self.clock.millisecond());
        }
        self.show();
        if self.client.networks().is_empty() && !matches!(self.file, File::Wrong(_)) {
            self.set_up(None);
        }
    }

    fn show(&mut self) {
        self.list.get_or_insert_with(List::default);
        self.later.push(FromPlugin::Show { view: LIST });
    }

    /// Ends the plugin, whose connections otherwise stay when the window closes.
    fn end(&mut self) {
        if let Some(warning) = self.warn() {
            self.say(warning);
        } else {
            self.client.stop();
            self.has_ended = true;
        }
    }

    fn run_in_list(&mut self, command: &str, chat: Option<ChatId>) {
        let now = self.clock.millisecond();
        if command == "irc-add" {
            return self.set_up(None);
        }
        let Some(chat) = chat else { return self.say("There is no network on this line") };
        let Some(network) = self.client.network(chat.network) else { return };
        let (id, name) = (network.id(), network.name().to_owned());
        // A bouncer has the settings of its networks.
        let root = network.parent().and_then(|parent| self.client.network(parent));
        let manager = root.map(|root| root.name().to_owned());
        let root = root.unwrap_or(network);
        let (root, state) = (root.id(), root.state());
        match command {
            "irc-open" => self.open_room(chat),
            "irc-join" if network.state() != State::Online => {
                self.say(Problem::Offline.to_string());
            }
            "irc-join" => {
                let form = Form::Text { initial: String::new() };
                self.ask(Purpose::Open(id), "Channel or nick: ".into(), form);
            }
            "irc-leave" => {
                if let Err(problem) = self.client.leave(chat, now) {
                    self.say(problem.to_string());
                }
            }
            "irc-edit" | "irc-remove" if manager.is_some() => {
                let manager = manager.unwrap_or_default();
                self.say(format!("The bouncer {manager} has the settings of {name}"));
            }
            "irc-edit" => self.set_up(Some(id)),
            "irc-remove" => {
                let label = format!("Remove {name} with its password and its messages?");
                self.ask(Purpose::Remove(id), label, Form::Confirmation);
            }
            "irc-connect" => match state {
                State::Connecting | State::Online | State::Unreachable(_) => {
                    self.client.disconnect(root);
                }
                _ => self.client.connect(root, now),
            },
            "irc-trust" => match state {
                State::Untrusted { fingerprint, .. } => {
                    let label = "Trust the certificate with this fingerprint?".into();
                    self.ask(Purpose::Trust(root, fingerprint), label, Form::Confirmation);
                }
                _ => self.say("There is no certificate that needs your decision"),
            },
            _ => {}
        }
    }

    fn ask(&mut self, purpose: Purpose, label: String, form: Form) {
        self.question = Some(purpose);
        self.later.push(FromPlugin::Ask { question: QUESTION, label, form });
    }

    /// Starts the setup of a new network, or that of a known one.
    fn set_up(&mut self, id: Option<NetworkId>) {
        if let File::Wrong(reason) = &self.file {
            return self.say(reason.clone());
        }
        let networks = self.client.settings();
        let old =
            id.and_then(|id| self.client.network(id)).map(|network| network.settings().clone());
        let own = old.as_ref().map(|old| old.name.clone());
        let names = networks.iter().map(|network| network.name.clone());
        let names = names.filter(|name| Some(name) != own.as_ref()).collect();
        self.ask_for_setup(Box::new(Setup::new(old, names)), id);
    }

    fn ask_for_setup(&mut self, setup: Box<Setup>, id: Option<NetworkId>) {
        let (label, form) = setup.question();
        self.ask(Purpose::Setup(setup, id), label, form);
    }

    pub(super) fn receive_answer(&mut self, answer: Option<Answer>) {
        let now = self.clock.millisecond();
        match (self.question.take(), answer) {
            (Some(Purpose::Setup(mut setup, id)), Some(answer)) => {
                let Some((settings, password)) = setup.answer(answer) else {
                    return self.ask_for_setup(setup, id);
                };
                match id {
                    Some(id) => self.client.edit(id, settings, password, now),
                    None => drop(self.client.add(settings, password, now)),
                }
                self.show();
            }
            (Some(Purpose::Open(network)), Some(Answer::Text(name))) if !name.trim().is_empty() => {
                if let Err(problem) = self.client.open_chat(network, name.trim(), now) {
                    self.say(problem.to_string());
                }
            }
            (Some(Purpose::Remove(network)), Some(Answer::Confirmed(true))) => {
                self.client.remove(network);
            }
            (Some(Purpose::Trust(id, shown)), Some(Answer::Confirmed(true))) => {
                let state = self.client.network(id).map(NetworkView::state);
                // The server can have another certificate by now.
                if matches!(state, Some(State::Untrusted { fingerprint, .. }) if fingerprint == shown)
                {
                    self.client.trust(id, now);
                }
            }
            _ => {}
        }
    }

    /// Sends the input, or runs the command in it.
    fn send(&mut self, id: ChatId, place: Place) {
        let text = place.input.unwrap_or_default();
        if text.trim().is_empty() {
            return self.say("The message is empty");
        }
        let shown = self.client.chat(id).and_then(|chat| room::shown(&chat.name, &text));
        match self.client.say(id, &text, self.clock.millisecond()) {
            Err(problem) => self.say(problem.to_string()),
            Ok(sent) => {
                let (view, new) = (place.view, String::new());
                self.tell(FromPlugin::Edit { view, old: text, new, cursor: Some(0) });
                if let Some((sent, room)) = sent.zip(self.room(id)) {
                    room.send(sent, shown);
                }
            }
        }
    }

    /// Completes the word before the cursor. Of several completions, the common start is inserted.
    fn complete(&mut self, id: ChatId, place: Place) {
        let cursor = place.cursor.and_then(|cursor| usize::try_from(cursor).ok());
        let input = place.input.unwrap_or_default();
        let Some(before) = cursor.and_then(|cursor| input.get(..cursor)) else { return };
        let completion = self.client.complete(id, before);
        let Some(common) = completion.words.iter().map(String::as_str).reduce(common_start) else {
            return self.say("There is no completion");
        };
        if common.len() > before.len() - completion.start {
            let new = format!("{}{common}", &before[..completion.start]);
            let cursor = u32::try_from(new.len()).ok();
            self.tell(FromPlugin::Edit { view: place.view, old: before.into(), new, cursor });
        }
        if completion.words.len() > 1 {
            let words = completion.words.iter().map(|word| word.trim_end_matches([':', ' ']));
            self.say(words.collect::<Vec<_>>().join("  "));
        }
    }
}

fn common_start<'a>(one: &'a str, other: &str) -> &'a str {
    let same = one.chars().zip(other.chars()).take_while(|(one, other)| one == other);
    &one[..same.map(|(character, _)| character.len_utf8()).sum()]
}
