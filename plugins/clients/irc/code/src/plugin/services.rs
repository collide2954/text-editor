//! The connections, the files and the keyring, which the plugin uses through the editor.

use text_editor_interface::{
    Call, ConnectionId, FromPlugin, Outcome, Problem, RequestId, Secret, Security, ServiceEvent,
};

use super::Plugin;
use crate::client::{Client, Positions};
use crate::file::{read_networks, write_networks};
use crate::interface::{Change, Closed, Input, Output};
use crate::settings::{Fingerprint, Settings};

const NETWORKS: &str = "networks.toml";
const POSITIONS: &str = "positions.toml";

/// The purpose of a call to the editor.
#[derive(Debug)]
pub(super) enum Asked {
    Networks,
    Positions,
    /// The present text of the file with the networks, before the plugin changes it.
    Text,
    /// The new text of the file.
    SaveNetworks(String),
    SavePositions,
    Password(String),
    ChangePassword,
    Connect(ConnectionId),
    Send(ConnectionId),
    Disconnect,
}

impl Asked {
    /// Whether the plugin has to wait for the end of the call before it ends itself.
    pub(super) const fn is_needed(&self) -> bool {
        !matches!(self, Self::Password(_) | Self::Connect(_) | Self::Send(_))
    }
}

/// The state of a change of the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Save {
    Idle,
    Running,
    /// The networks have changed again since the start.
    Outdated,
}

/// The file with the networks.
#[derive(Debug)]
pub(super) enum File {
    Loading,
    /// The text of the file. It is empty if there is no file.
    Loaded {
        text: String,
        save: Save,
    },
    /// The reason for which the file cannot be read. The plugin does not change such a file.
    Wrong(String),
}

impl Plugin {
    /// Requests the files. The plugin connects to the networks when both are loaded.
    pub(super) fn load(&mut self) {
        (self.file, self.positions) = (File::Loading, None);
        self.call(Call::Load { name: POSITIONS.into() }, Asked::Positions);
        self.call(Call::Load { name: NETWORKS.into() }, Asked::Networks);
    }

    fn call(&mut self, call: Call, asked: Asked) {
        let request = RequestId(self.next_request);
        self.next_request += 1;
        self.waiting.insert(request, asked);
        self.tell(FromPlugin::Call { request, call });
    }

    /// Does what the client needs, and returns the changes for the window.
    pub(super) fn serve(&mut self) -> Vec<Change> {
        let mut changes = Vec::new();
        while let Some(output) = self.client.output() {
            let (call, asked) = match output {
                Output::Connect { connection, host, port, tls, certificate } => {
                    let trusted = certificate.map(|Fingerprint(certificate)| certificate);
                    let security = if tls { Security::Tls { trusted } } else { Security::Plain };
                    let call = Call::Connect { connection, host, port, security };
                    (call, Asked::Connect(connection))
                }
                Output::Send(connection, data) => {
                    (Call::Send { connection, data }, Asked::Send(connection))
                }
                Output::Close(connection) => (Call::Disconnect { connection }, Asked::Disconnect),
                Output::LoadPassword(name) => {
                    (Call::LoadSecret { name: name.clone() }, Asked::Password(name))
                }
                Output::SavePassword(name, Secret(password)) => {
                    let value = password.into_bytes();
                    (Call::SaveSecret { name, value }, Asked::ChangePassword)
                }
                Output::DeletePassword(name) => {
                    (Call::DeleteSecret { name }, Asked::ChangePassword)
                }
                Output::SaveSettings => {
                    self.save_networks();
                    continue;
                }
                Output::SavePositions => {
                    if let Ok(text) = toml_edit::ser::to_string(self.client.positions()) {
                        let call = Call::Save { name: POSITIONS.into(), content: text.into() };
                        self.call(call, Asked::SavePositions);
                    }
                    continue;
                }
                Output::Changed(change) => {
                    changes.push(change);
                    continue;
                }
            };
            self.call(call, asked);
        }
        changes
    }

    pub(super) fn receive_event(&mut self, event: ServiceEvent) {
        let input = match event {
            ServiceEvent::Received { connection, data } => Input::Received(connection, data),
            ServiceEvent::Disconnected { connection, reason } => {
                let reason = reason.unwrap_or_else(|| "The server closed the connection".into());
                Input::Closed(connection, Closed::Failed(reason))
            }
            _ => return,
        };
        self.client.handle(input, self.clock.millisecond());
    }

    pub(super) fn receive_reply(&mut self, request: RequestId, result: Result<Outcome, Problem>) {
        let Some(asked) = self.waiting.remove(&request) else { return };
        let input = match (asked, result) {
            (Asked::Connect(connection), Ok(_)) => Input::Opened(connection),
            (Asked::Connect(connection), Err(Problem::Untrusted { certificate, reason })) => {
                let fingerprint = Fingerprint(certificate);
                Input::Closed(connection, Closed::Certificate { fingerprint, reason })
            }
            (Asked::Send(connection), Ok(_)) => Input::Written(connection),
            (Asked::Connect(connection) | Asked::Send(connection), Err(problem)) => {
                // The end of the connection can be the reason. The client has then received it before.
                Input::Closed(connection, Closed::Failed(problem.to_string()))
            }
            (Asked::Password(name), result) => Input::Password(name, read_password(result)),
            (Asked::Positions, result) => return self.receive_positions(result),
            (Asked::Networks, result) => return self.receive_networks(result),
            (Asked::Text, result) => return self.change_networks(result),
            (Asked::SaveNetworks(new), result) => {
                if let (File::Loaded { text, .. }, Ok(_)) = (&mut self.file, &result) {
                    *text = new;
                }
                return self.end_save(result.err().map(|problem| problem.to_string()));
            }
            (Asked::ChangePassword, Err(problem)) => {
                return self.say(format!("The keyring has not changed. {problem}"));
            }
            (Asked::SavePositions, Err(problem)) => {
                return self.say(format!("The read positions are not saved. {problem}"));
            }
            (Asked::ChangePassword | Asked::SavePositions | Asked::Disconnect, _) => return,
        };
        self.client.handle(input, self.clock.millisecond());
    }

    fn receive_positions(&mut self, result: Result<Outcome, Problem>) {
        let positions = read_text(POSITIONS, result).and_then(|text| {
            toml_edit::de::from_str(&text).map_err(|_| format!("{POSITIONS} has a wrong format"))
        });
        // Without them, the plugin shows some messages as new that are not.
        self.positions = Some(positions.unwrap_or_else(|reason| {
            self.say(reason);
            Positions::new()
        }));
        self.start();
    }

    fn receive_networks(&mut self, result: Result<Outcome, Problem>) {
        self.file = match read_text(NETWORKS, result) {
            Ok(text) => File::Loaded { text, save: Save::Idle },
            Err(reason) => File::Wrong(reason),
        };
        self.start();
    }

    /// Connects to the networks if both files are loaded, and runs the commands that wait.
    fn start(&mut self) {
        let networks = match &self.file {
            _ if self.positions.is_none() => return,
            File::Loading => return,
            File::Loaded { text, .. } => read_networks(text),
            File::Wrong(_) => Ok(Vec::new()),
        };
        let networks = networks.unwrap_or_else(|reason| {
            self.file = File::Wrong(reason);
            Vec::new()
        });
        let now = self.clock.millisecond();
        self.client = Client::new(networks, self.positions.take().unwrap_or_default());
        self.client.handle(Input::Watched(self.is_attached), now);
        self.client.connect_all(now);
        self.renew_list();
        for (command, place) in std::mem::take(&mut self.early) {
            self.run(&command, place);
        }
    }

    fn save_networks(&mut self) {
        let File::Loaded { save, .. } = &mut self.file else { return };
        if *save == Save::Idle {
            *save = Save::Running;
            self.call(Call::Load { name: NETWORKS.into() }, Asked::Text);
        } else {
            *save = Save::Outdated;
        }
    }

    /// Writes the networks into the present text of the file. If someone else has changed the file,
    /// it stays as it is.
    fn change_networks(&mut self, result: Result<Outcome, Problem>) {
        let File::Loaded { text: known, .. } = &self.file else { return };
        let networks: Vec<Settings> = self.client.settings().into_iter().cloned().collect();
        let new = read_text(NETWORKS, result).and_then(|text| {
            if text != *known {
                let advice = "M-x irc-disconnect and M-x irc read it again";
                return Err(format!("another program has changed {NETWORKS}. {advice}"));
            }
            write_networks(&text, &networks)
        });
        match new {
            Ok(new) => {
                let call = Call::Save { name: NETWORKS.into(), content: new.clone().into() };
                self.call(call, Asked::SaveNetworks(new));
            }
            Err(reason) => self.end_save(Some(reason)),
        }
    }

    fn end_save(&mut self, problem: Option<String>) {
        let File::Loaded { save, .. } = &mut self.file else { return };
        let is_outdated = std::mem::replace(save, Save::Idle) == Save::Outdated;
        if let Some(problem) = problem {
            self.say(format!("The networks are not saved: {problem}"));
        } else if is_outdated {
            self.save_networks();
        }
    }
}

fn read_text(name: &str, result: Result<Outcome, Problem>) -> Result<String, String> {
    match result {
        Ok(Outcome::Loaded(Some(content))) => {
            String::from_utf8(content).map_err(|_| format!("{name} is not valid UTF-8"))
        }
        Ok(_) => Ok(String::new()),
        Err(problem) => Err(problem.to_string()),
    }
}

fn read_password(result: Result<Outcome, Problem>) -> Result<Option<Secret>, String> {
    match result {
        Ok(Outcome::Secret(Some(password))) => match String::from_utf8(password) {
            Ok(password) => Ok(Some(Secret(password))),
            Err(_) => Err("The password in the keyring is not valid UTF-8".into()),
        },
        Ok(_) => Ok(None),
        Err(problem) => Err(problem.to_string()),
    }
}
