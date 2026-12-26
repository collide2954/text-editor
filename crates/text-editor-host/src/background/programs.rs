//! The programs that a plugin runs without a terminal. Another process guards each of them, so that no
//! program continues without the background host.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::io;
use std::path::PathBuf;
use std::pin::pin;
use std::process::Stdio;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use text_editor_interface::{Outcome, Problem, Program, RequestId, ServiceEvent, Stream, ToPlugin};
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::{Child, Command};
use tokio::sync::{mpsc, oneshot};
use tokio::task::spawn_local;
use tokio::time::timeout;
use tokio::{join, select};

use super::projects::Projects;
use crate::environment::Environment;
use crate::server::quiet;

/// The maximum number of programs of a plugin at the same time.
const MOST: usize = 16;
/// The maximum size of a part of an output in bytes.
const PART: usize = 32 * 1024;
/// The time for the rest of the output after the end of a program. Another process can keep the output
/// open forever.
const REST: Duration = Duration::from_secs(1);

/// The programs that run, with the senders that stop them.
type Running = Rc<RefCell<BTreeMap<RequestId, oneshot::Sender<()>>>>;

pub struct Programs {
    /// The path of this program, which also guards the others.
    host: PathBuf,
    /// The programs that the manifest names.
    names: Vec<String>,
    projects: Arc<Projects>,
    /// The queue is short, so that a program waits while the plugin has not read its output.
    events: mpsc::Sender<ToPlugin>,
    running: Running,
}

impl Programs {
    pub fn new(
        host: PathBuf,
        names: Vec<String>,
        projects: Arc<Projects>,
        events: mpsc::Sender<ToPlugin>,
    ) -> Self {
        Self { host, names, projects, events, running: Running::default() }
    }

    /// Returns an error unless the plugin can run a program in a folder.
    pub fn check(&self, program: &Program) -> Result<(PathBuf, Option<Environment>), Problem> {
        if !self.names.contains(&program.name) {
            return Err(Problem::NotAllowed);
        }
        self.projects.folder(&program.folder).map_err(Problem::Failed)
    }

    /// Starts a program. Its outcome follows its output.
    pub fn start(
        &self,
        request: RequestId,
        program: &Program,
        variables: Vec<(String, String)>,
    ) -> Result<(), Problem> {
        let (folder, environment) = self.check(program)?;
        if self.running.borrow().len() >= MOST {
            return Err(Problem::Failed("The plugin runs too many programs".into()));
        }
        let missing = || Problem::Failed(format!("{} is not installed", program.name));
        let path = Environment::find(environment.as_ref(), &program.name).ok_or_else(missing)?;
        let mut command = Command::new(&self.host);
        if let Some(environment) = &environment {
            environment.activate(command.as_std_mut());
        }
        command.arg("guard").arg(path).args(&program.arguments);
        command.current_dir(folder).envs(variables);
        command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        quiet(command.as_std_mut());
        let child = command.spawn().map_err(|error| Problem::Failed(error.to_string()))?;
        let (stop, stopped) = oneshot::channel();
        self.running.borrow_mut().insert(request, stop);
        let (events, running) = (self.events.clone(), Rc::clone(&self.running));
        spawn_local(async move {
            let result = follow(request, child, stopped, &events).await;
            running.borrow_mut().remove(&request);
            let result = result.map_err(|error| Problem::Failed(error.to_string()));
            let _ = events.send(ToPlugin::Replied { request, result }).await;
        });
        Ok(())
    }

    /// Ends a program. Its outcome follows as usual.
    pub fn stop(&self, request: RequestId) {
        self.running.borrow_mut().remove(&request);
    }
}

/// Forwards the output of a program until its end. The guard ends the program as soon as its input
/// closes, which also happens if the caller drops the future.
async fn follow(
    request: RequestId,
    mut child: Child,
    stopped: oneshot::Receiver<()>,
    events: &mpsc::Sender<ToPlugin>,
) -> io::Result<Outcome> {
    let mut input = child.stdin.take();
    let output = forward(child.stdout.take(), request, Stream::Output, events);
    let errors = forward(child.stderr.take(), request, Stream::Errors, events);
    let mut printing = pin!(async { join!(output, errors) });
    let mut end = pin!(child.wait());
    let mut stopped = pin!(stopped);
    let mut is_printing = true;
    let status = loop {
        select! {
            _ = &mut printing, if is_printing => is_printing = false,
            _ = &mut stopped, if input.is_some() => input = None,
            status = &mut end => break status?,
        }
    };
    if is_printing {
        let _ = timeout(REST, printing).await;
    }
    Ok(Outcome::Exited { code: status.code() })
}

async fn forward(
    output: Option<impl AsyncRead + Unpin>,
    request: RequestId,
    stream: Stream,
    events: &mpsc::Sender<ToPlugin>,
) {
    let Some(mut output) = output else { return };
    let mut buffer = vec![0; PART];
    while let Ok(length @ 1..) = output.read(&mut buffer).await {
        let text = buffer[..length].to_vec();
        let event = ServiceEvent::Printed { request, stream, text };
        if events.send(ToPlugin::Service(event)).await.is_err() {
            return;
        }
    }
}
