//! The calls of one plugin. The files and the keyring have their own threads, because both can wait
//! for a slow disk or for the user.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;

use text_editor_interface::{
    Answer, Call, FromPlugin, Outcome, Problem, QuestionId, RequestId, ToPlugin, encode,
};
use text_editor_plugin::Right;
use tokio::sync::mpsc::{self, UnboundedSender};

use super::files::PluginFiles;
use super::network::Network;
use super::runner::Program;
use super::secrets::Secrets;
use super::sound::Sound;

enum FileJob {
    Call(RequestId, Call),
    Select(QuestionId, String),
}

pub struct Services {
    rights: BTreeSet<Right>,
    reply: UnboundedSender<ToPlugin>,
    files: Sender<FileJob>,
    secrets: Sender<(RequestId, Call)>,
    sound: RefCell<Sound>,
    network: Network,
}

impl Services {
    /// `arrivals` gets the messages about connections, and `tell` the messages for the user.
    pub fn new(
        program: &Program,
        reply: UnboundedSender<ToPlugin>,
        arrivals: mpsc::Sender<ToPlugin>,
        tell: Arc<Mutex<impl Fn(Vec<u8>) + Send + 'static>>,
    ) -> Self {
        let (files, jobs) = channel();
        let (answer, folder) = (reply.clone(), program.folder.clone());
        thread::spawn(move || {
            let mut files = PluginFiles::new(folder);
            for job in jobs {
                let message = match job {
                    FileJob::Call(request, call) => {
                        ToPlugin::Replied { request, result: files.answer(call) }
                    }
                    FileJob::Select(question, path) => {
                        let file = files.select(&path).inspect_err(|error| {
                            let said = encode(&FromPlugin::Say(error.clone())).unwrap_or_default();
                            tell.lock().unwrap_or_else(PoisonError::into_inner)(said);
                        });
                        ToPlugin::Answered { question, answer: file.ok().map(Answer::File) }
                    }
                };
                let _ = answer.send(message);
            }
        });
        let (secrets, calls) = channel::<(RequestId, Call)>();
        let (keyring, answer) = (Secrets::new(&program.id, &program.name), reply.clone());
        thread::spawn(move || {
            for (request, call) in calls {
                let _ = answer.send(ToPlugin::Replied { request, result: keyring.answer(&call) });
            }
        });
        let sound = RefCell::new(Sound::new(reply.clone()));
        let network = Network::new(program.reach(), arrivals);
        Self { rights: program.rights.clone(), reply, files, secrets, sound, network }
    }

    pub fn select(&self, question: QuestionId, path: String) {
        let _ = self.files.send(FileJob::Select(question, path));
    }

    pub fn run(&self, request: RequestId, call: Call) {
        let right = match call {
            Call::LoadSecret { .. } | Call::SaveSecret { .. } | Call::DeleteSecret { .. } => {
                Some(Right::Keyring)
            }
            Call::Create { .. } => Some(Right::Downloads),
            Call::Play { .. } | Call::StopPlayback | Call::Record | Call::StopRecording => {
                Some(Right::Sound)
            }
            // The network checks each address.
            Call::Connect { .. } | Call::Send { .. } | Call::Disconnect { .. } => {
                self.network.run(request, call);
                return;
            }
            // The user has selected the file, or it is one of the plugin itself.
            Call::Read { .. }
            | Call::Append { .. }
            | Call::Finish { .. }
            | Call::Load { .. }
            | Call::Save { .. } => None,
        };
        if right.is_some_and(|right| !self.rights.contains(&right)) {
            let result = Err(Problem::NotAllowed);
            let _ = self.reply.send(ToPlugin::Replied { request, result });
            return;
        }
        match right {
            Some(Right::Keyring) => drop(self.secrets.send((request, call))),
            Some(Right::Sound) => self.sound.borrow_mut().run(request, call),
            _ => drop(self.files.send(FileJob::Call(request, call))),
        }
    }
}

/// Returns the result of a call that belongs to another service.
pub const fn wrong() -> Result<Outcome, Problem> {
    Err(Problem::NotAllowed)
}
