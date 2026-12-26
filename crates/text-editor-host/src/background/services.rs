//! The calls of one plugin. The files and the keyring have their own threads, because both can wait
//! for a slow disk or for the user.

use std::cell::{Cell, RefCell};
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
use super::programs::Programs;
use super::projects::Projects;
use super::runner::Program;
use super::secrets::Secrets;
use super::sound::Sound;

enum FileJob {
    Call(RequestId, Call),
    Select(QuestionId, String),
    SelectFolder(QuestionId, String),
}

pub struct Services {
    rights: BTreeSet<Right>,
    reply: UnboundedSender<ToPlugin>,
    files: Sender<FileJob>,
    secrets: Sender<(RequestId, Call)>,
    sound: RefCell<Sound>,
    network: Network,
    projects: Arc<Projects>,
    programs: Programs,
    has_window: Cell<bool>,
}

impl Services {
    /// `arrivals` gets the messages about connections and the output of programs, and `tell` the messages
    /// for the user.
    pub fn new(
        program: &Program,
        reply: UnboundedSender<ToPlugin>,
        arrivals: mpsc::Sender<ToPlugin>,
        tell: Arc<Mutex<impl Fn(Vec<u8>) + Send + 'static>>,
    ) -> Self {
        let projects = Arc::new(Projects::new(&program.data, &program.holder));
        let (files, jobs) = channel();
        let (answer, folder) = (reply.clone(), program.folder.clone());
        let own = Arc::clone(&projects);
        thread::spawn(move || {
            let mut files = PluginFiles::new(folder);
            for job in jobs {
                let message = match job {
                    FileJob::Call(request, call) => {
                        let result = match call {
                            Call::ReadFile { .. }
                            | Call::ListFolder { .. }
                            | Call::ReadPart { .. } => own.answer(&call),
                            call => files.answer(call),
                        };
                        ToPlugin::Replied { request, result }
                    }
                    FileJob::Select(question, path) => {
                        selected(question, files.select(&path).map(Answer::File), &tell)
                    }
                    FileJob::SelectFolder(question, path) => {
                        selected(question, own.add_folder(&path).map(Answer::Folder), &tell)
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
        let network = Network::new(program.reach(), arrivals.clone());
        let names = program.programs.clone();
        let programs = Programs::new(program.host.clone(), names, Arc::clone(&projects), arrivals);
        Self {
            rights: program.rights.clone(),
            reply,
            files,
            secrets,
            sound,
            network,
            projects,
            programs,
            has_window: Cell::new(false),
        }
    }

    pub fn select(&self, question: QuestionId, path: String, is_folder: bool) {
        let job = if is_folder { FileJob::SelectFolder } else { FileJob::Select };
        let _ = self.files.send(job(question, path));
    }

    /// Reads what the calls depend on from a message to the plugin.
    pub fn notice(&self, message: &ToPlugin) {
        match message {
            ToPlugin::RunIn { project, .. } | ToPlugin::RunAt { project: Some(project), .. } => {
                self.projects.add(project.clone());
            }
            ToPlugin::Attached { .. } => self.has_window.set(true),
            ToPlugin::Detached => self.has_window.set(false),
            _ => {}
        }
    }

    fn refuse(&self, request: RequestId, problem: Problem) {
        let _ = self.reply.send(ToPlugin::Replied { request, result: Err(problem) });
    }

    /// Whether the window can do what the host has checked. If not, the plugin gets the reason.
    fn is_for_window(&self, request: RequestId, result: Result<(), Problem>) -> bool {
        let window = || Problem::Failed("No window is open".into());
        let result = result.and_then(|()| self.has_window.get().then_some(()).ok_or_else(window));
        result.map_err(|problem| self.refuse(request, problem)).is_ok()
    }

    /// Runs a call. Returns `true` if the window must do that instead.
    pub fn run(&self, request: RequestId, call: Call) -> bool {
        let right = match call {
            Call::LoadSecret { .. } | Call::SaveSecret { .. } | Call::DeleteSecret { .. } => {
                Some(Right::Keyring)
            }
            Call::Create { .. } | Call::OpenFolder { .. } => Some(Right::Downloads),
            Call::Play { .. } | Call::StopPlayback | Call::Record | Call::StopRecording => {
                Some(Right::Sound)
            }
            // The network checks each address.
            Call::Connect { .. } | Call::Send { .. } | Call::Disconnect { .. } => {
                self.network.run(request, call);
                return false;
            }
            Call::Start { program, variables } => {
                if let Err(problem) = self.programs.start(request, &program, variables) {
                    self.refuse(request, problem);
                }
                return false;
            }
            Call::Stop { request } => {
                self.programs.stop(request);
                return false;
            }
            Call::RunInTerminal(program) => {
                return self.is_for_window(request, self.programs.check(&program).map(drop));
            }
            Call::OpenDocument { path } => {
                let result = self.projects.check_document(&path).map_err(Problem::Failed);
                return self.is_for_window(request, result);
            }
            // The user has selected the file or its folder or trusts its project, or it is one of the
            // plugin itself.
            // Only a plugin with the right can open a folder.
            Call::Read { .. }
            | Call::Append { .. }
            | Call::Finish { .. }
            | Call::Load { .. }
            | Call::Save { .. }
            | Call::ReadFile { .. }
            | Call::ListFolder { .. }
            | Call::ReadPart { .. }
            | Call::Delete { .. }
            | Call::Write { .. }
            | Call::Sync { .. }
            | Call::CloseFolder { .. }
            | Call::DeleteFolder { .. } => None,
        };
        if right.is_some_and(|right| !self.rights.contains(&right)) {
            self.refuse(request, Problem::NotAllowed);
            return false;
        }
        match right {
            Some(Right::Keyring) => drop(self.secrets.send((request, call))),
            Some(Right::Sound) => self.sound.borrow_mut().run(request, call),
            _ => drop(self.files.send(FileJob::Call(request, call))),
        }
        false
    }
}

/// Returns the message for a plugin after the user has selected something. If it cannot be used, `tell`
/// gets the reason for the user.
fn selected(
    question: QuestionId,
    answer: Result<Answer, String>,
    tell: &Mutex<impl Fn(Vec<u8>)>,
) -> ToPlugin {
    let answer = answer.map_err(|reason| {
        let said = encode(&FromPlugin::Say(reason)).unwrap_or_default();
        tell.lock().unwrap_or_else(PoisonError::into_inner)(said);
    });
    ToPlugin::Answered { question, answer: answer.ok() }
}

/// Returns the result of a call that belongs to another service.
pub const fn wrong() -> Result<Outcome, Problem> {
    Err(Problem::NotAllowed)
}
