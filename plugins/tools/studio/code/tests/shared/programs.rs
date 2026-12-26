//! The programs of a plugin, as the host runs them.

use std::collections::HashMap;
use std::process::Stdio;

use text_editor_interface::{
    Call, FromPlugin, Outcome, Problem, RequestId, ServiceEvent, Stream, ToPlugin,
};
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::{Child, Command};
use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::oneshot;
use tokio::task::{JoinHandle, spawn_local};
use tokio::{join, select};

pub struct Programs {
    plugin: UnboundedSender<ToPlugin>,
    running: HashMap<RequestId, (oneshot::Sender<()>, JoinHandle<()>)>,
}

impl Programs {
    pub fn new(plugin: UnboundedSender<ToPlugin>) -> Self {
        Self { plugin, running: HashMap::new() }
    }

    /// Answers a call of the plugin about programs. Returns any other message.
    pub async fn receive(&mut self, message: FromPlugin) -> Option<FromPlugin> {
        let FromPlugin::Call { request, call } = message else { return Some(message) };
        let plugin = self.plugin.clone();
        match call {
            Call::Start { program, variables } => {
                let mut command = Command::new(&program.name);
                command.args(program.arguments).envs(variables).current_dir(program.folder);
                command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
                #[cfg(unix)]
                command.process_group(0);
                let Ok(mut child) = command.kill_on_drop(true).spawn() else {
                    let problem = Problem::Failed(format!("{} is not installed", program.name));
                    let _ = plugin.send(ToPlugin::Replied { request, result: Err(problem) });
                    return None;
                };
                let (stop, stopped) = oneshot::channel::<()>();
                let work = spawn_local(async move {
                    let is_stopped = select! {
                        () = follow(&mut child, request, &plugin) => false,
                        _ = stopped => true,
                    };
                    if is_stopped {
                        child.kill().await.unwrap();
                    }
                    let code = child.wait().await.unwrap().code();
                    let result = Ok(Outcome::Exited { code });
                    let _ = plugin.send(ToPlugin::Replied { request, result });
                });
                self.running.insert(request, (stop, work));
            }
            Call::Stop { request } => {
                let (stop, work) = self.running.remove(&request).unwrap();
                let _ = stop.send(());
                work.await.unwrap();
            }
            call => return Some(FromPlugin::Call { request, call }),
        }
        None
    }
}

async fn follow(child: &mut Child, request: RequestId, plugin: &UnboundedSender<ToPlugin>) {
    let output = forward(child.stdout.take(), Stream::Output, request, plugin);
    let errors = forward(child.stderr.take(), Stream::Errors, request, plugin);
    join!(output, errors);
}

async fn forward(
    output: Option<impl AsyncRead + Unpin>,
    stream: Stream,
    request: RequestId,
    plugin: &UnboundedSender<ToPlugin>,
) {
    let Some(mut output) = output else { return };
    let mut buffer = [0; 1024];
    while let Ok(length @ 1..) = output.read(&mut buffer).await {
        let text = buffer[..length].to_vec();
        let _ = plugin.send(ToPlugin::Service(ServiceEvent::Printed { request, stream, text }));
    }
}
