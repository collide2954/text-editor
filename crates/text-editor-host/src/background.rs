//! The background host, which runs the code of the plugins. It starts with the first plugin, stays when
//! the window closes, and exits after the last plugin has ended.

mod files;
mod folders;
mod network;
mod programs;
mod projects;
mod runner;
mod secrets;
mod services;
mod sound;
#[cfg(windows)]
mod sparse;
mod tls;

use std::collections::BTreeMap;
use std::env::current_exe;
use std::io::{self, BufReader};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Sender, channel};
use std::thread;
use std::time::{Duration, Instant};

use interprocess::local_socket::prelude::*;
use interprocess::local_socket::{Listener, Stream};
use text_editor_interface::{QuestionId, ToPlugin};
use text_editor_plugin::Package;
use text_editor_protocol::{read, write};
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};

use crate::allowed::Allowed;
use crate::link::{FromBackground, Place, ToBackground, version};
use crate::packages::Packages;
use runner::{Order, Program, Runner};

/// The time without a window and a plugin after which the background host exits.
const IDLE: Duration = Duration::from_secs(5);
/// The time in which all plugins must end before the background host exits.
const LAST: Duration = Duration::from_secs(3);
const PAUSE: Duration = Duration::from_millis(50);

type Window = u32;

enum Event {
    Connected(Window, Sender<FromBackground>),
    Asked(Window, ToBackground),
    Closed(Window),
    /// The body of a message of a plugin for the window. The number is the one of its run.
    Said(String, u32, Vec<u8>),
    /// A plugin has ended, with the reason.
    Ended(String, u32, String),
}

struct Running {
    run: u32,
    name: String,
    hash: [u8; 32],
    /// Whether the plugin continues without a window.
    stays: bool,
    input: UnboundedSender<Order>,
    window: Option<Window>,
}

struct Background {
    data: PathBuf,
    /// The path of this program.
    host: PathBuf,
    packages: Packages,
    allowed: Allowed,
    runner: Runner,
    windows: BTreeMap<Window, Sender<FromBackground>>,
    running: BTreeMap<String, Running>,
    runs: u32,
    events: Sender<Event>,
}

/// Returns an error if the code of a plugin cannot run in this host.
pub fn check_code(wasm: &[u8]) -> Result<(), String> {
    Runner::new(None).and_then(|runner| runner.check(wasm)).map_err(|error| format!("{error:#}"))
}

/// Runs the background host until it is no longer needed. Returns at once if another one is running.
pub fn run(data: &Path) -> io::Result<()> {
    let place = Place::new(data);
    place.create()?;
    let Some(_lock) = place.lock()? else { return Ok(()) };
    // The end of a terminal ends the programs of its session.
    #[cfg(unix)]
    let _ = rustix::process::setsid();
    let listener = place.listen()?;
    let (sender, events) = channel();
    let own = sender.clone();
    thread::spawn(move || accept(&listener, &own));
    let mut background = Background {
        data: data.to_owned(),
        host: current_exe()?,
        packages: Packages::new(data),
        allowed: Allowed::new(data),
        runner: Runner::new(Some(&data.join("compiled"))).map_err(io::Error::other)?,
        windows: BTreeMap::new(),
        running: BTreeMap::new(),
        runs: 0,
        events: sender,
    };
    loop {
        let event = if background.is_idle() {
            let Ok(event) = events.recv_timeout(IDLE) else { return Ok(()) };
            event
        } else {
            events.recv().map_err(io::Error::other)?
        };
        if matches!(event, Event::Asked(_, ToBackground::Quit)) {
            break;
        }
        background.handle(event);
    }
    // Each plugin gets the time to save its state.
    let mut count = background.running.len();
    background.running.clear();
    let end = Instant::now() + LAST;
    while count > 0
        && let Ok(event) = events.recv_timeout(end.saturating_duration_since(Instant::now()))
    {
        count -= usize::from(matches!(event, Event::Ended(..)));
    }
    Ok(())
}

fn accept(listener: &Listener, events: &Sender<Event>) {
    let mut next = 0;
    loop {
        match listener.accept() {
            Ok(stream) => {
                serve(next, stream, events);
                next += 1;
            }
            Err(_) => thread::sleep(PAUSE),
        }
    }
}

/// Forwards the messages of a window on two threads.
fn serve(window: Window, stream: Stream, events: &Sender<Event>) {
    let stream = Arc::new(stream);
    let writer = Arc::clone(&stream);
    let (tell, messages) = channel::<FromBackground>();
    thread::spawn(move || messages.iter().try_for_each(|message| write(&mut &*writer, &message)));
    let _ = events.send(Event::Connected(window, tell));
    let events = events.clone();
    thread::spawn(move || {
        let mut reader = BufReader::new(&*stream);
        while let Ok(Some(message)) = read(&mut reader) {
            if message == ToBackground::Close || events.send(Event::Asked(window, message)).is_err()
            {
                break;
            }
        }
        let _ = events.send(Event::Closed(window));
    });
}

impl Background {
    fn is_idle(&self) -> bool {
        self.windows.is_empty() && self.running.is_empty()
    }

    fn tell(&self, window: Option<Window>, message: FromBackground) {
        if let Some(window) = window.and_then(|window| self.windows.get(&window)) {
            let _ = window.send(message);
        }
    }

    fn handle(&mut self, event: Event) {
        match event {
            Event::Connected(window, tell) => drop(self.windows.insert(window, tell)),
            Event::Closed(window) => self.leave(window),
            Event::Asked(window, message) => self.answer(window, message),
            Event::Said(plugin, run, body) => {
                let running = self.running.get(&plugin).filter(|running| running.run == run);
                if let Some(running) = running {
                    self.tell(running.window, FromBackground::Message { plugin, body });
                }
            }
            Event::Ended(plugin, run, reason) => {
                if self.running.get(&plugin).is_some_and(|running| running.run == run) {
                    self.end(&plugin, reason);
                }
            }
        }
    }

    /// Ends the plugins of a window that has closed, except those with a lasting connection.
    fn leave(&mut self, window: Window) {
        self.windows.remove(&window);
        self.running.retain(|_, running| {
            if running.window.take_if(|own| *own == window).is_none() {
                return true;
            }
            running.stays && running.input.send(Order::Tell(ToPlugin::Detached)).is_ok()
        });
        self.runner.wake();
    }

    fn answer(&mut self, window: Window, message: ToBackground) {
        match message {
            ToBackground::Hello { .. } => {
                let waiting = self.running.iter().filter(|(_, running)| running.window.is_none());
                let waiting = waiting.map(|(plugin, _)| plugin.clone()).collect();
                let hello = FromBackground::Hello { version: version(), waiting };
                self.tell(Some(window), hello);
            }
            ToBackground::Attach { plugin, hash, holder, zone, width } => {
                match self.attach(window, &plugin, hash, &holder) {
                    Ok(running) => {
                        let _ = running.input.send(Order::Tell(ToPlugin::Attached { zone, width }));
                    }
                    Err(reason) => {
                        self.tell(Some(window), FromBackground::Ended { plugin, reason });
                    }
                }
            }
            ToBackground::Message { plugin, body } => {
                if let Ok(message) = text_editor_interface::decode(&body) {
                    self.order(window, &plugin, Order::Tell(message));
                }
            }
            ToBackground::Select { plugin, question, path, is_folder } => {
                let order = Order::Select { question: QuestionId(question), path, is_folder };
                self.order(window, &plugin, order);
            }
            ToBackground::Stop { plugin } => {
                let name = self.running.get(&plugin).map(|running| running.name.clone());
                self.end(&plugin, format!("{} has stopped", name.unwrap_or_default()));
            }
            ToBackground::Quit | ToBackground::Close => {}
        }
    }

    /// Sends an order to a plugin that this window uses.
    fn order(&self, window: Window, plugin: &str, order: Order) {
        let running = self.running.get(plugin);
        if let Some(running) = running.filter(|running| running.window == Some(window)) {
            let _ = running.input.send(order);
        }
    }

    /// Connects a window to a plugin in place of an earlier window. A plugin of another version
    /// restarts.
    fn attach(
        &mut self,
        window: Window,
        plugin: &str,
        hash: [u8; 32],
        holder: &str,
    ) -> Result<&Running, String> {
        if let Some(old) = self.running.get(plugin).filter(|running| running.hash != hash) {
            let reason = format!("Another window has started another version of {}", old.name);
            self.end(plugin, reason);
        }
        if !self.running.contains_key(plugin) {
            let running = self.start(plugin, hash, holder)?;
            self.running.insert(plugin.to_owned(), running);
        }
        let Some(running) = self.running.get_mut(plugin) else { return Err(String::new()) };
        let earlier = running.window.replace(window).filter(|earlier| *earlier != window);
        let reason = format!("Another window uses {} now", running.name);
        self.tell(earlier, FromBackground::Ended { plugin: plugin.to_owned(), reason });
        Ok(&self.running[plugin])
    }

    /// Starts the code of a plugin on its own thread. The messages to it wait until it runs.
    fn start(&mut self, plugin: &str, hash: [u8; 32], holder: &str) -> Result<Running, String> {
        let package = self.packages.get(&hash).ok_or("The package of the plugin is missing")?;
        let package = Package::read(&package)?;
        let (id, code) = (&package.manifest.id, package.manifest.code.as_ref());
        let code = code.filter(|_| id == plugin).ok_or("The plugin does not have code")?;
        let name = package.manifest.name.clone();
        if !code.rights().iter().all(|right| self.allowed.has_right(holder, right)) {
            return Err(format!("{name} does not have all of its rights"));
        }
        if let Some(program) = code.programs.iter().find(|name| !self.allowed.has(holder, name)) {
            return Err(format!("{name} is not allowed to run {program}"));
        }
        self.runs += 1;
        let run = self.runs;
        let program = Program {
            id: id.clone(),
            name: name.clone(),
            folder: self.data.join("plugin-data").join(id),
            wasm: package.file(&code.wasm)?.to_vec(),
            rights: code.rights.iter().copied().collect(),
            data: self.data.clone(),
            holder: holder.to_owned(),
            host: self.host.clone(),
            programs: code.programs.clone(),
        };
        let (input, orders) = unbounded_channel();
        let (events, id, runner) = (self.events.clone(), id.clone(), self.runner.clone());
        thread::spawn(move || {
            let (own, tell) = (id.clone(), events.clone());
            let reason = runner.run(&program, orders, move |body| {
                let _ = tell.send(Event::Said(own.clone(), run, body));
            });
            let _ = events.send(Event::Ended(id, run, reason));
        });
        Ok(Running { run, name, hash, stays: code.stays, input, window: None })
    }

    /// Closes the input of a plugin, which then ends.
    fn end(&mut self, plugin: &str, reason: String) {
        if let Some(running) = self.running.remove(plugin) {
            let plugin = plugin.to_owned();
            self.tell(running.window, FromBackground::Ended { plugin, reason });
            drop(running);
            self.runner.wake();
        }
    }
}
