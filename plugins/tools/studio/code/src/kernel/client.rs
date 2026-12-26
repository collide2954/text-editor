use std::collections::VecDeque;
use std::future::pending;
use std::pin::pin;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use text_editor_interface::{Calls, Program, RunningProgram, Stream};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::oneshot;
use tokio::time::{Instant, sleep_until, timeout};
use zeromq::{DealerSocket, SocketRecv, SocketSend, ZmqMessage, ZmqResult};

use super::connection::{Ports, Sockets, secret};
use super::message::{Message, Signer};
use super::output::{Fault, Output};
use super::outputs::{LARGEST, Outputs};
use super::paper::clean;

/// The Python package that provides the kernel.
pub const PACKAGE: &str = "ipykernel";
/// The code that starts the kernel.
const START: &str = include_str!("start.py");
/// The variable with the key of the kernel, which `start.py` removes.
const VARIABLE: &str = "TEXT_EDITOR_KERNEL";
/// Number of bytes that are kept from the end of each output of the program.
const KEPT: usize = 16 * 1024;
/// Time in which a kernel can end on its own after a request.
const GRACE: Duration = Duration::from_secs(2);
/// Time after which the client requests the state of a starting kernel again.
const AGAIN: Duration = Duration::from_millis(500);
/// The minimum time between two reports of the outputs of a run.
const PAUSE: Duration = Duration::from_millis(50);
/// Time after which a run ends, although one of its last two messages is missing.
const QUIET: Duration = Duration::from_secs(2);
/// Time in which the last messages of a kernel can arrive after its end.
const LAST_WORDS: Duration = Duration::from_millis(100);

/// The error of interrupted code.
pub const INTERRUPTED: &str = "KeyboardInterrupt";
/// The end of the reason that the editor sends for a missing program.
const MISSING: &str = " is not installed";
/// The name of the expression in a request.
const VALUE: &str = "value";

/// An event of a kernel.
#[derive(Clone, Debug, PartialEq)]
pub enum Told {
    /// The kernel is ready to run code. The language includes its version.
    Ready {
        language: String,
    },
    Started(u64),
    /// All outputs of a run so far.
    Outputs(u64, Vec<Output>),
    Done {
        run: u64,
        end: End,
        time: Duration,
    },
    /// The value of an expression, or the reason why it has none.
    Answered(u64, Result<Value, String>),
    /// A request failed, but the kernel continues.
    Notice(String),
    /// The kernel has ended. This is the last event.
    Stopped(Stop),
}

/// The end of a run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    Finished,
    Failed,
    /// The code did not run, because a run before it failed or was interrupted.
    Skipped,
    /// The kernel ended while the code ran.
    Lost,
}

/// The reason for the end of a kernel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stop {
    /// The client has closed it.
    Closed,
    /// The editor did not start the program.
    Refused(String),
    /// Neither the environment of the project nor the system has the program.
    NoPython,
    /// The package `ipykernel` is not installed.
    NoKernel,
    Ended(String),
}

/// Returns the program that starts `ipykernel` in a folder of a project, with the Python of the
/// project.
pub fn own(folder: &str) -> Program {
    let arguments = vec!["-c".into(), START.into(), LARGEST.to_string()];
    Program { name: "python".into(), arguments, folder: folder.to_owned() }
}

/// A running kernel. It ends when this is dropped.
#[derive(Debug)]
pub struct Kernel {
    jobs: UnboundedSender<Job>,
}

#[derive(Debug)]
enum Job {
    Run(u64, Work),
    Interrupt,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Work {
    Code(String),
    Expression(String),
}

impl Kernel {
    /// Returns a kernel, which accepts code immediately and runs it as soon as it is ready. The future
    /// does the work, and ends after the kernel.
    pub fn start(
        calls: Rc<Calls>,
        program: Program,
        tell: impl Fn(Told) + 'static,
    ) -> (Self, impl Future<Output = ()>) {
        let (jobs, waiting) = unbounded_channel();
        let work = async move {
            let mut client = Client::new(&tell);
            let (key, data) = secret();
            let program = calls.start(program, vec![(VARIABLE.into(), data.to_string())]);
            let stop = client.live(program, &Signer::new(&key), waiting).await;
            client.give_up();
            tell(Told::Stopped(stop));
        };
        (Self { jobs }, work)
    }

    /// Adds code to the end of the queue. The number identifies the run in the events.
    pub fn run(&self, number: u64, code: &str) {
        // After the end of the kernel, the job is ignored. `Told::Stopped` has reported the end.
        let _ = self.jobs.send(Job::Run(number, Work::Code(code.to_owned())));
    }

    /// Evaluates an expression after the code in the queue. The value arrives as the JSON of its
    /// `_repr_mimebundle_`. This does not change the history or the names of the kernel.
    pub fn ask(&self, number: u64, expression: &str) {
        let _ = self.jobs.send(Job::Run(number, Work::Expression(expression.to_owned())));
    }

    /// Interrupts the running code, and clears the queue.
    pub fn interrupt(&self) {
        let _ = self.jobs.send(Job::Interrupt);
    }
}

struct Client<'a> {
    tell: &'a dyn Fn(Told),
    waiting: VecDeque<(u64, Work)>,
    current: Option<Run>,
    /// The time of the last request for the state of the kernel.
    asked: Option<Instant>,
    language: Option<String>,
    /// Whether outputs arrive. The first ones are lost until the channel is open.
    is_heard: bool,
    is_ready: bool,
}

/// The running code.
struct Run {
    number: u64,
    /// The value of the expression, or `None` for a run of code.
    answer: Option<Result<Value, String>>,
    id: String,
    outputs: Outputs,
    /// The time of the first change of the outputs since the last report.
    changed: Option<Instant>,
    told: Option<Instant>,
    began: Instant,
    /// The time of the last message about this run.
    heard: Instant,
    end: Option<End>,
    /// The error in the reply.
    fault: Option<Fault>,
    is_idle: bool,
    /// Whether the kernel has started the code.
    has_begun: bool,
    /// Whether the user wants to interrupt the code, and the kernel does not know it yet.
    stops: bool,
}

enum Heard {
    Shell(ZmqMessage),
    News(ZmqMessage),
}

impl<'a> Client<'a> {
    fn new(tell: &'a dyn Fn(Told)) -> Self {
        Self {
            tell,
            waiting: VecDeque::new(),
            current: None,
            asked: None,
            language: None,
            is_heard: false,
            is_ready: false,
        }
    }

    /// Handles jobs and messages until the client or the program ends.
    async fn live(
        &mut self,
        mut program: RunningProgram<'_>,
        signer: &Signer,
        mut jobs: UnboundedReceiver<Job>,
    ) -> Stop {
        let (ports, known) = oneshot::channel::<Ports>();
        let mut ports = Some(ports);
        let mut connecting = pin!(async {
            match known.await {
                Ok(ports) => ports.connect().await,
                Err(_) => pending().await,
            }
        });
        let mut sockets: Option<Sockets> = None;
        let (mut output, mut errors) = (Vec::new(), Vec::new());
        loop {
            if let Some(sockets) = &mut sockets
                && let Some(request) = self.request(signer)
                && let Err(error) = send(&mut sockets.shell, request).await
            {
                return Stop::Ended(error.to_string());
            }
            if let Some(sockets) = &mut sockets
                && let Some(request) = self.interruption(signer)
                && send(&mut sockets.control, request).await.is_err()
            {
                (self.tell)(Told::Notice("The kernel did not receive the interrupt".into()));
            }
            let wake = self.wake();
            tokio::select! {
                result = &mut connecting, if sockets.is_none() => match result {
                    Ok(connected) => sockets = Some(connected),
                    Err(error) => return Stop::Ended(error.to_string()),
                },
                heard = hear(&mut sockets) => self.take(signer, heard),
                job = jobs.recv() => match job {
                    Some(Job::Run(number, work)) => self.waiting.push_back((number, work)),
                    Some(Job::Interrupt) => self.interrupt(),
                    None => {
                        if shut_down(signer, sockets.as_mut()).await {
                            let end = async { while program.next().await.is_some() {} };
                            let _ = timeout(GRACE, end).await;
                        }
                        return Stop::Closed;
                    }
                },
                part = program.next() => match part {
                    Some((Stream::Output, part)) => {
                        keep(&mut output, &part);
                        if let Some(found) = Ports::find(&String::from_utf8_lossy(&output))
                            && let Some(ports) = ports.take()
                        {
                            let _ = ports.send(found);
                        }
                    }
                    Some((Stream::Errors, part)) => keep(&mut errors, &part),
                    None => break,
                },
                () = sleep(wake) => {}
            }
            self.tick();
        }
        let code = match program.end().await {
            Ok(code) => code,
            Err(error) if error.ends_with(MISSING) => return Stop::NoPython,
            Err(error) => return Stop::Refused(error),
        };
        // The last messages can still be on their way.
        while sockets.is_some()
            && let Ok(heard) = timeout(LAST_WORDS, hear(&mut sockets)).await
        {
            self.take(signer, heard);
        }
        reason(code, &String::from_utf8_lossy(&errors))
    }

    /// Returns the next request to the kernel, if one is due.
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
        let (number, work) = self.waiting.pop_front()?;
        let (code, expressions) = match &work {
            Work::Code(code) => (code.as_str(), json!({})),
            Work::Expression(expression) => ("", json!({VALUE: expression})),
        };
        let is_silent = matches!(work, Work::Expression(_));
        let content = json!({
            "code": code,
            "silent": is_silent,
            "store_history": !is_silent,
            "user_expressions": expressions,
            "allow_stdin": false,
            "stop_on_error": true,
        });
        let (id, request) = signer.request("execute_request", &content);
        self.current = Some(Run {
            number,
            answer: is_silent.then(|| Err("The kernel sent no value".into())),
            id,
            outputs: Outputs::default(),
            changed: None,
            told: None,
            began: now,
            heard: now,
            end: None,
            fault: None,
            is_idle: false,
            has_begun: false,
            stops: false,
        });
        if !is_silent {
            (self.tell)(Told::Started(number));
        }
        Some(request)
    }

    /// Returns the time of the next step that does not wait for a message.
    fn wake(&self) -> Option<Instant> {
        if !self.is_ready {
            return self.asked.map(|asked| asked + AGAIN);
        }
        let run = self.current.as_ref()?;
        let quiet = run.is_ending().then(|| run.heard + QUIET);
        run.due().into_iter().chain(quiet).min()
    }

    fn take(&mut self, signer: &Signer, heard: Heard) {
        let (is_news, message) = match heard {
            Heard::Shell(message) => (false, message),
            Heard::News(message) => (true, message),
        };
        // Any program on the computer can send messages to these ports.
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

    /// Reports the events that are due.
    fn tick(&mut self) {
        let Some(run) = &mut self.current else { return };
        let now = Instant::now();
        let is_done =
            run.is_ending() && (run.end.is_some() && run.is_idle || now >= run.heard + QUIET);
        if is_done {
            run.finish();
        }
        if is_done || run.due().is_some_and(|due| now >= due) {
            run.tell(self.tell);
        }
        if is_done && let Some(run) = self.current.take() {
            if let Some(answer) = run.answer {
                return (self.tell)(Told::Answered(run.number, answer));
            }
            let end = run.end.unwrap_or(End::Failed);
            (self.tell)(Told::Done { run: run.number, end, time: run.heard - run.began });
            if end == End::Failed {
                self.skip("The kernel is not running");
            }
        }
    }

    /// Clears the queue. The reason is the answer to the questions in it.
    fn skip(&mut self, reason: &str) {
        for (run, work) in self.waiting.drain(..) {
            (self.tell)(match work {
                Work::Code(_) => Told::Done { run, end: End::Skipped, time: Duration::ZERO },
                Work::Expression(_) => Told::Answered(run, Err(reason.into())),
            });
        }
    }

    fn interrupt(&mut self) {
        self.skip(INTERRUPTED);
        if let Some(run) = &mut self.current {
            // A second interrupt goes out even if the message about the start was lost.
            run.has_begun |= run.stops;
            run.stops = true;
        }
    }

    /// Returns the request to interrupt the running code, if one is due. The kernel ignores an
    /// interrupt before the start of the code, and the request can overtake the code on its way.
    fn interruption(&mut self, signer: &Signer) -> Option<Vec<Vec<u8>>> {
        let run = self.current.as_mut().filter(|run| run.has_begun && run.stops)?;
        run.stops = false;
        Some(signer.request("interrupt_request", &json!({})).1)
    }

    /// Ends all runs after the end of the kernel.
    fn give_up(&mut self) {
        if let Some(mut run) = self.current.take() {
            run.tell(self.tell);
            let end = if run.is_idle { run.end } else { None };
            let time = run.began.elapsed();
            (self.tell)(match run.answer {
                Some(answer) => Told::Answered(run.number, answer),
                None => Told::Done { run: run.number, end: end.unwrap_or(End::Lost), time },
            });
        }
        self.skip("The kernel is not running");
    }
}

impl Run {
    fn take(&mut self, message: &Message) {
        let now = Instant::now();
        self.heard = now;
        let state = &message.content["execution_state"];
        match message.kind.as_str() {
            "execute_reply" => {
                let is_ok = message.content["status"] == "ok";
                self.end = Some(if is_ok { End::Finished } else { End::Failed });
                self.fault = (!is_ok).then(|| fault(&message.content));
                if self.answer.is_some() {
                    let content = &message.content;
                    self.answer = Some(value(if is_ok {
                        &content["user_expressions"][VALUE]
                    } else {
                        content
                    }));
                }
            }
            "status" => {
                self.is_idle |= state == "idle";
                // The kernel does not send `execute_input` for an expression.
                self.has_begun |= self.answer.is_some() && state == "busy";
            }
            "execute_input" => self.has_begun = true,
            _ => {
                if self.answer.is_none() && self.outputs.hear(message) {
                    self.changed.get_or_insert(now);
                }
            }
        }
    }

    /// Whether one of the last two messages has arrived, which are the reply and the idle state. The
    /// kernel cannot send a message with some characters.
    const fn is_ending(&self) -> bool {
        self.end.is_some() || self.is_idle
    }

    /// Adds an error that no output contains.
    fn finish(&mut self) {
        let fault = match self.end {
            Some(_) => self.fault.take(),
            None => Some(own_fault("NoReply", "The kernel did not send the result of this code")),
        };
        if self.answer.is_none() && fault.is_some_and(|fault| self.outputs.fail(fault)) {
            self.changed.get_or_insert_with(Instant::now);
        }
    }

    /// Returns the time when the changed outputs are due.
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

/// Returns the error in a reply.
fn fault(reply: &Value) -> Fault {
    let word = |name: &str| clean(reply[name].as_str().unwrap_or_default());
    if reply["status"] == "aborted" {
        return own_fault("Aborted", "The kernel did not run this code");
    }
    Fault { name: word("ename"), value: word("evalue"), trace: Arc::default() }
}

/// Returns an error that the client reports itself.
fn own_fault(name: &str, value: &str) -> Fault {
    Fault { name: name.into(), value: value.into(), trace: Arc::default() }
}

/// Returns the value of an expression from the reply to its request.
fn value(reply: &Value) -> Result<Value, String> {
    if reply["status"] == "ok" {
        return Ok(reply["data"]["application/json"].clone());
    }
    let word = |name: &str| reply[name].as_str().unwrap_or_default();
    Err(format!("{}: {}", word("ename"), word("evalue")))
}

/// Adds a part to an output, and keeps its end.
fn keep(output: &mut Vec<u8>, part: &[u8]) {
    output.extend_from_slice(part);
    output.drain(..output.len().saturating_sub(KEPT));
}

/// Returns the reason why the program ended.
fn reason(code: Option<i32>, errors: &str) -> Stop {
    let errors = clean(errors);
    // Some versions of Python quote the name of the module.
    if errors.replace('\'', "").contains(&format!("No module named {PACKAGE}")) {
        return Stop::NoKernel;
    }
    let last = errors.lines().rev().map(str::trim).find(|line| !line.is_empty());
    Stop::Ended(match (code, last) {
        // The last line is not the reason if a signal has ended the program. The code is then higher.
        (Some(..=128), Some(last)) => last.to_owned(),
        (Some(code), _) => format!("exit code {code}"),
        (None, _) => "no exit code".into(),
    })
}

async fn sleep(until: Option<Instant>) {
    match until {
        Some(until) => sleep_until(until).await,
        None => pending().await,
    }
}

/// Waits for the next message. A canceled wait does not lose messages.
async fn hear(sockets: &mut Option<Sockets>) -> Heard {
    let Some(sockets) = sockets else { return pending().await };
    loop {
        tokio::select! {
            // The reply to a request can arrive before its last output.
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
        // Repeated errors must not keep the processor busy.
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

/// Requests the end of the kernel, and returns whether the request was sent.
async fn shut_down(signer: &Signer, sockets: Option<&mut Sockets>) -> bool {
    let Some(sockets) = sockets else { return false };
    let (_, request) = signer.request("shutdown_request", &json!({"restart": false}));
    send(&mut sockets.control, request).await.is_ok()
}
