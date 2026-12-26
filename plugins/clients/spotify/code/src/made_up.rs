//! The start for the test in the real host. All requests go to a server on this computer, and memory takes
//! the place of the keyring. The released plugin is built without this.

use std::collections::BTreeMap;

use text_editor_interface::{Call, FromPlugin, Outcome, RequestId, ToPlugin};
use tokio::join;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

use crate::Servers;

/// The request for the file with the port, which is none of the requests of the plugin.
const PORT: RequestId = RequestId(u64::MAX);

pub async fn run(mut messages: UnboundedReceiver<ToPlugin>, editor: UnboundedSender<FromPlugin>) {
    let (plugin, own_messages) = unbounded_channel();
    let (own_editor, mut from_plugin) = unbounded_channel();
    let _ =
        editor.send(FromPlugin::Call { request: PORT, call: Call::Load { name: "port".into() } });
    let port = loop {
        match messages.recv().await {
            Some(ToPlugin::Replied { request: PORT, result: Ok(Outcome::Loaded(Some(port))) }) => {
                break String::from_utf8_lossy(&port).into_owned();
            }
            Some(ToPlugin::Replied { request: PORT, .. }) | None => return,
            Some(message) => drop(plugin.send(message)),
        }
    };
    let address = format!("http://127.0.0.1:{port}");
    let Ok(servers) = Servers::new(&address, &format!("{address}/v1")) else { return };
    let replies = plugin.clone();
    let hear = async {
        while let Some(message) = messages.recv().await {
            let _ = plugin.send(message);
        }
        drop(plugin);
    };
    let tell = async {
        let mut secrets = BTreeMap::new();
        while let Some(message) = from_plugin.recv().await {
            let FromPlugin::Call { request, call } = message else {
                let _ = editor.send(message);
                continue;
            };
            let outcome = match call {
                Call::LoadSecret { name } => Outcome::Secret(secrets.get(&name).cloned()),
                Call::SaveSecret { name, value } => {
                    secrets.insert(name, value);
                    Outcome::Done
                }
                Call::DeleteSecret { name } => {
                    secrets.remove(&name);
                    Outcome::Done
                }
                call => {
                    let _ = editor.send(FromPlugin::Call { request, call });
                    continue;
                }
            };
            let _ = replies.send(ToPlugin::Replied { request, result: Ok(outcome) });
        }
    };
    join!(hear, tell, crate::run(servers, own_messages, own_editor));
}
