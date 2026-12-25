use std::collections::VecDeque;
use std::future::pending;
use std::io;
use std::pin::pin;
use std::process::ExitStatus;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::runtime::Builder;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::time::{Instant, sleep_until, timeout};
use zeromq::{DealerSocket, SocketRecv, SocketSend, ZmqMessage, ZmqResult};

use crate::connection::{Connection, Sockets};
use crate::message::{Message, Signer};
use crate::output::{Output, Outputs};
use crate::process::Process;
use crate::spec::Launch;

/// How often a kernel is started when its ports are taken.
const STARTS: usize = 3;
/// How long to wait before the kernel is asked again whether it is ready.
const AGAIN: Duration = Duration::from_millis(500);
/// The outputs of a run are not told more often than this.
const PAUSE: Duration = Duration::from_millis(50);
/// A run is over when its last message does not come for so long.
const QUIET: Duration = Duration::from_secs(2);
/// How long to listen for the last words of a kernel that has ended.
const LAST_WORDS: Duration = Duration::from_millis(100);

/// What a client tells about its kernel.
#[derive(Clone, Debug, PartialEq)]
pub enum Told {
    /// The kernel can run code. The language comes with its version.
    Ready {
        language: String,
    },
    Started(u64),
    /// All that a run has given up to now.
    Outputs(u64, Vec<Output>),
    Done {
        run: u64,
        end: End,
        time: Duration,
    },
    /// Something did not work, but the kernel goes on.
    Notice(String),
    /// The kernel is gone. Nothing else is told after this.
    Stopped(Stop),
}

/// How a run ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    Finished,
    Failed,
    /// The code did not run, because a run before it failed or was interrupted.
    Skipped,
    /// The kernel ended while the code ran.
    Lost,
}

/// Why a kernel is gone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stop {
    /// The client was asked to stop it.
    Closed,
    /// The Python has no `ipykernel`.
    NoKernel,
    Ended(String),
}

/// A kernel that runs beside the editor. It ends when this is dropped.
#[derive(Debug)]
pub struct Kernel {
    jobs: UnboundedSender<Job>,
    thread: JoinHandle<()>,
}

#[derive(Debug)]
enum Job {
    Run(u64, String),
    Interrupt,
}

impl Kernel {
    /// Starts a kernel. Code can be given to it at once.
    pub fn start(launch: Launch, tell: impl Fn(Told) + Send + 'static) -> Self {
        let (jobs, waiting) = unbounded_channel();
        let thread = thread::spawn(move || {
            let runtime = Builder::new_current_thread().enable_all().build();
            let mut client = Client::new(&launch, &tell);
            let stop = match runtime {
                Ok(runtime) => runtime.block_on(client.start(waiting)),
                Err(error) => Stop::Ended(error.to_string()),
            };
            client.give_up();
            tell(Told::Stopped(stop));
        });
        Self { jobs, thread }
    }

    /// Runs code after all code that waits already. The number names the run in what is told.
    pub fn run(&self, number: u64, code: &str) {
        // Without a kernel the job goes nowhere, and `Told::Stopped` has said so.
        let _ = self.jobs.send(Job::Run(number, code.to_owned()));
    }

    /// Stops the code that runs, and takes back the code that waits.
    pub fn interrupt(&self) {
        let _ = self.jobs.send(Job::Interrupt);
    }

    /// Ends the kernel and waits until it is gone.
    pub fn close(self) {
        drop(self.jobs);
        let _ = self.thread.join();
    }
}

struct Client<'a> {
    launch: &'a Launch,
    tell: &'a dyn Fn(Told),
    waiting: VecDeque<(u64, String)>,
    current: Option<Run>,
    /// When the kernel was asked whether it is ready.
    asked: Option<Instant>,
    language: Option<String>,
    /// The outputs arrive too. The first ones get lost while the channel is being opened.
    is_heard: bool,
    is_ready: bool,
}

/// The code that runs now.
struct Run {
    number: u64,
    id: String,
    outputs: Outputs,
    /// When the outputs changed that are not told yet.
    changed: Option<Instant>,
    told: Option<Instant>,
    began: Instant,
    /// When the kernel sent something about this run.
    heard: Instant,
    end: Option<End>,
    is_idle: bool,
}

enum Heard {
    Shell(ZmqMessage),
    News(ZmqMessage),
}

impl<'a> Client<'a> {
    fn new(launch: &'a Launch, tell: &'a dyn Fn(Told)) -> Self {
        Self {
            launch,
            tell,
            waiting: VecDeque::new(),
            current: None,
            asked: None,
            language: None,
            is_heard: false,
            is_ready: false,
        }
    }

    /// Starts the kernel, and starts it again when another program has taken its ports.
    async fn start(&mut self, mut jobs: UnboundedReceiver<Job>) -> Stop {
        for _ in 1..STARTS {
            match self.live(&mut jobs).await {
                Stop::Ended(reason) if !self.is_ready && is_port_taken(&reason) => {
                    (self.asked, self.language, self.is_heard) = (None, None, false);
                }
                stop => return stop,
            }
        }
        self.live(&mut jobs).await
    }

    /// Works with the kernel until one of the two ends.
    async fn live(&mut self, jobs: &mut UnboundedReceiver<Job>) -> Stop {
        let connection = match Connection::new() {
            Ok(connection) => connection,
            Err(error) => return Stop::Ended(error.to_string()),
        };
        let mut process = match Process::start(self.launch, connection.file()) {
            Ok(process) => process,
            Err(error) => return Stop::Ended(error),
        };
        let signer = connection.signer();
        let mut connecting = pin!(connection.connect());
        let mut sockets: Option<Sockets> = None;
        loop {
            if let Some(sockets) = &mut sockets
                && let Some(request) = self.request(&signer)
                && let Err(error) = send(&mut sockets.shell, request).await
            {
                process.end(false).await;
                return Stop::Ended(error.to_string());
            }
            let wake = self.wake();
            tokio::select! {
                result = &mut connecting, if sockets.is_none() => match result {
                    Ok(connected) => sockets = Some(connected),
                    Err(error) => {
                        process.end(false).await;
                        return Stop::Ended(error.to_string());
                    }
                },
                heard = hear(&mut sockets) => self.take(&signer, heard),
                job = jobs.recv() => match job {
                    Some(Job::Run(number, code)) => self.waiting.push_back((number, code)),
                    Some(Job::Interrupt) => {
                        self.interrupt(&signer, &process, sockets.as_mut()).await;
                    }
                    None => {
                        let is_asked = shut_down(&signer, sockets.as_mut()).await;
                        process.end(is_asked).await;
                        return Stop::Closed;
                    }
                },
                status = process.wait() => {
                    return self.end(&signer, &mut process, sockets, status).await;
                }
                () = sleep(wake) => {}
            }
            self.tick();
        }
    }

    /// The next request for the kernel, if it is time for one.
    fn request(&mut self, signer: &Signer) -> Option<Vec<Vec<u8>>> {
        let now = Instant::now();
        if !self.is_ready {
            if self.asked.is_some_and(|asked| now < asked + AGAIN) {
                return None;
            }
            self.asked = Some(now);
            return Some(signer.request("kernel_info_request", &json!({})).1);
        }
        if self.current.is_some() {
            return None;
        }
        let (number, code) = self.waiting.pop_front()?;
        let content = json!({
            "code": code,
            "silent": false,
            "store_history": true,
            "user_expressions": {},
            "allow_stdin": false,
            "stop_on_error": true,
        });
        let (id, request) = signer.request("execute_request", &content);
        self.current = Some(Run {
            number,
            id,
            outputs: Outputs::default(),
            changed: None,
            told: None,
            began: now,
            heard: now,
            end: None,
            is_idle: false,
        });
        (self.tell)(Told::Started(number));
        Some(request)
    }

    /// When there is something to do again without a message.
    fn wake(&self) -> Option<Instant> {
        if !self.is_ready {
            return self.asked.map(|asked| asked + AGAIN);
        }
        let run = self.current.as_ref()?;
        let quiet = run.end.map(|_| run.heard + QUIET);
        run.due().into_iter().chain(quiet).min()
    }

    fn take(&mut self, signer: &Signer, heard: Heard) {
        let (is_news, message) = match heard {
            Heard::Shell(message) => (false, message),
            Heard::News(message) => (true, message),
        };
        // Each program of the computer can send something to these ports.
        let Ok(message) = signer.read(&message.into_vec()) else { return };
        self.is_heard |= is_news;
        if message.kind == "kernel_info_reply" {
            let language = &message.content["language_info"];
            let word = |name: &str| language[name].as_str().unwrap_or_default();
            self.language = Some(format!("{} {}", word("name"), word("version")));
        }
        if !self.is_ready
            && self.is_heard
            && let Some(language) = self.language.take()
        {
            self.is_ready = true;
            (self.tell)(Told::Ready { language });
        }
        if let Some(run) = &mut self.current
            && message.parent.as_ref() == Some(&run.id)
        {
            run.take(&message);
        }
    }

    /// Tells what is due.
    fn tick(&mut self) {
        let Some(run) = &mut self.current else { return };
        let now = Instant::now();
        let is_done = run.end.is_some() && (run.is_idle || now >= run.heard + QUIET);
        if is_done || run.due().is_some_and(|due| now >= due) {
            run.tell(self.tell);
        }
        if is_done && let Some(run) = self.current.take() {
            let end = run.end.unwrap_or(End::Finished);
            (self.tell)(Told::Done { run: run.number, end, time: run.heard - run.began });
            if end == End::Failed {
                self.skip();
            }
        }
    }

    /// Takes back all code that waits.
    fn skip(&mut self) {
        for (run, _) in self.waiting.drain(..) {
            (self.tell)(Told::Done { run, end: End::Skipped, time: Duration::ZERO });
        }
    }

    async fn interrupt(
        &mut self,
        signer: &Signer,
        process: &Process,
        sockets: Option<&mut Sockets>,
    ) {
        self.skip();
        if self.current.is_none() {
            return;
        }
        let is_sent = if self.launch.takes_interrupt_message {
            let (_, request) = signer.request("interrupt_request", &json!({}));
            match sockets {
                Some(sockets) => send(&mut sockets.control, request).await.is_ok(),
                None => false,
            }
        } else {
            process.interrupt()
        };
        if !is_sent {
            (self.tell)(Told::Notice("this kernel can't be interrupted".into()));
        }
    }

    /// Listens for the last words of a kernel that has ended.
    async fn end(
        &mut self,
        signer: &Signer,
        process: &mut Process,
        mut sockets: Option<Sockets>,
        status: io::Result<ExitStatus>,
    ) -> Stop {
        while sockets.is_some()
            && let Ok(heard) = timeout(LAST_WORDS, hear(&mut sockets)).await
        {
            self.take(signer, heard);
        }
        process.reason(status).await
    }

    /// Ends all runs, because there is no kernel for them.
    fn give_up(&mut self) {
        if let Some(mut run) = self.current.take() {
            run.tell(self.tell);
            let end = if run.is_idle { run.end } else { None };
            let time = run.began.elapsed();
            (self.tell)(Told::Done { run: run.number, end: end.unwrap_or(End::Lost), time });
        }
        self.skip();
    }
}

impl Run {
    fn take(&mut self, message: &Message) {
        let now = Instant::now();
        self.heard = now;
        let state = &message.content["execution_state"];
        match message.kind.as_str() {
            "execute_reply" if message.content["status"] == "ok" => self.end = Some(End::Finished),
            "execute_reply" => self.end = Some(End::Failed),
            "status" => self.is_idle |= state == &Value::from("idle"),
            _ => {
                if self.outputs.hear(message) {
                    self.changed.get_or_insert(now);
                }
            }
        }
    }

    /// When the changed outputs are to be told.
    fn due(&self) -> Option<Instant> {
        let changed = self.changed?;
        Some(self.told.map_or(changed, |told| told + PAUSE))
    }

    fn tell(&mut self, tell: &dyn Fn(Told)) {
        if self.changed.take().is_some() {
            self.told = Some(Instant::now());
            tell(Told::Outputs(self.number, self.outputs.list()));
        }
    }
}

/// Knows the error of Linux, the one of `ZeroMQ` on Windows and the one of Windows.
fn is_port_taken(reason: &str) -> bool {
    let errors = ["ddress already in use", "ddress in use", "one usage of each socket address"];
    errors.iter().any(|error| reason.contains(error))
}

async fn sleep(until: Option<Instant>) {
    match until {
        Some(until) => sleep_until(until).await,
        None => pending().await,
    }
}

/// Waits for the next message. A wait that is given up loses none.
async fn hear(sockets: &mut Option<Sockets>) -> Heard {
    let Some(sockets) = sockets else { return pending().await };
    loop {
        tokio::select! {
            // The answer to a request comes before the end of its outputs is known.
            message = sockets.news.recv() => {
                if let Ok(message) = message {
                    return Heard::News(message);
                }
            }
            message = sockets.shell.recv() => {
                if let Ok(message) = message {
                    return Heard::Shell(message);
                }
            }
        }
        // A broken message must not make this loop take all of the computer.
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
}

async fn send(socket: &mut DealerSocket, request: Vec<Vec<u8>>) -> ZmqResult<()> {
    let mut frames = request.into_iter();
    let mut message = ZmqMessage::from(frames.next().unwrap_or_default());
    for frame in frames {
        message.push_back(frame.into());
    }
    socket.send(message).await
}

/// Asks the kernel to end, and returns whether it was asked.
async fn shut_down(signer: &Signer, sockets: Option<&mut Sockets>) -> bool {
    let Some(sockets) = sockets else { return false };
    let (_, request) = signer.request("shutdown_request", &json!({"restart": false}));
    send(&mut sockets.control, request).await.is_ok()
}
