use std::io;
use std::path::Path;
use std::process::{ExitStatus, Stdio};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use tokio::io::AsyncReadExt;
use tokio::process::{Child, ChildStderr};
use tokio::task::JoinHandle;
use tokio::time::timeout;

use crate::kernel::Stop;
use crate::paper::clean;
use crate::spec::{CONNECTION_FILE, Launch};

/// How many bytes of what the kernel complained about last are kept.
const KEPT: usize = 16 * 1024;
/// How long a kernel can take to end by itself.
const GRACE: Duration = Duration::from_secs(2);

/// The program of a kernel.
pub struct Process {
    child: Child,
    complaints: Arc<Mutex<Vec<u8>>>,
    reader: JoinHandle<()>,
}

impl Process {
    pub fn start(launch: &Launch, file: &Path) -> Result<Self, String> {
        let file = file.display().to_string();
        let mut words = launch.command.iter().map(|word| word.replace(CONNECTION_FILE, &file));
        let program = words.next().ok_or("the kernel has no command")?;
        let mut command = std::process::Command::new(&program);
        command.args(words).envs(&launch.variables);
        command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
        if let Some(folder) = &launch.folder {
            command.current_dir(folder);
        }
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            // A signal then reaches the programs of the code too, but not the editor.
            command.process_group(0);
            // The kernel ends when this program is gone.
            command.env("JPY_PARENT_PID", std::process::id().to_string());
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        let mut command = tokio::process::Command::from(command);
        let child = command.kill_on_drop(true).spawn();
        let mut child = child.map_err(|error| format!("{program} does not run: {error}"))?;
        let complaints = Arc::default();
        let reader = tokio::spawn(read(child.stderr.take(), Arc::clone(&complaints)));
        Ok(Self { child, complaints, reader })
    }

    /// Waits for the end of the program. A wait that is given up can start again.
    pub async fn wait(&mut self) -> io::Result<ExitStatus> {
        self.child.wait().await
    }

    /// Says why the program ended.
    pub async fn reason(&mut self, status: io::Result<ExitStatus>) -> Stop {
        // A program that the code started can keep the pipe open.
        let _ = timeout(Duration::from_millis(200), &mut self.reader).await;
        let complaints = self.complaints.lock().unwrap_or_else(PoisonError::into_inner);
        let complaints = clean(&String::from_utf8_lossy(&complaints));
        if complaints.contains("No module named ipykernel")
            || complaints.contains("No module named 'ipykernel")
        {
            return Stop::NoKernel;
        }
        let last = complaints.lines().rev().map(str::trim).find(|line| !line.is_empty());
        Stop::Ended(match (status, last) {
            // The last line says nothing about a signal from outside.
            (Ok(status), Some(last)) if status.code().is_some() => last.to_owned(),
            (Ok(status), _) => status.to_string(),
            (Err(error), _) => error.to_string(),
        })
    }

    /// Stops the code with a signal, and returns whether this is possible.
    #[cfg_attr(windows, expect(clippy::unused_self, reason = "Windows has no such signal"))]
    pub fn interrupt(&self) -> bool {
        #[cfg(unix)]
        return self.signal(rustix::process::Signal::INT);
        #[cfg(not(unix))]
        false
    }

    /// Waits a moment for the end of the program, and then ends it with all that it started.
    pub async fn end(&mut self, is_asked: bool) {
        if !is_asked || timeout(GRACE, self.child.wait()).await.is_err() {
            #[cfg(unix)]
            self.signal(rustix::process::Signal::KILL);
            let _ = self.child.kill().await;
        }
    }

    #[cfg(unix)]
    fn signal(&self, signal: rustix::process::Signal) -> bool {
        let id = self.child.id().and_then(|id| i32::try_from(id).ok());
        let group = id.and_then(rustix::process::Pid::from_raw);
        group.is_some_and(|group| rustix::process::kill_process_group(group, signal).is_ok())
    }
}

/// Reads what the kernel complains about, so that its pipe is never full.
async fn read(pipe: Option<ChildStderr>, complaints: Arc<Mutex<Vec<u8>>>) {
    let Some(mut pipe) = pipe else { return };
    let mut chunk = [0; 4096];
    while let Ok(length @ 1..) = pipe.read(&mut chunk).await {
        let mut kept = complaints.lock().unwrap_or_else(PoisonError::into_inner);
        kept.extend_from_slice(&chunk[..length]);
        let extra = kept.len().saturating_sub(KEPT);
        kept.drain(..extra);
    }
}
