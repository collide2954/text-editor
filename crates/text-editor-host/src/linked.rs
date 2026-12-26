use std::collections::BTreeSet;
use std::io::{self, BufReader};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};

use interprocess::local_socket::Stream;
use text_editor_protocol::{Event, read, write};

use crate::link::{FromBackground, Link, Place, ToBackground};
use crate::outlet::Outlet;

/// The plugins with code that one window uses. A thread sends the messages, because the start of the
/// background host takes time.
pub struct Linked {
    messages: Option<Sender<ToBackground>>,
    thread: Option<JoinHandle<()>>,
    outlet: Outlet,
}

impl Linked {
    /// If the background host is running, this tells which plugins are without a window. `host` is the
    /// path of this program, which also runs as the background host.
    pub fn new(data: &Path, host: &Path, tell: impl Fn(Event) + Send + Sync + 'static) -> Self {
        let outlet = Outlet::new(Arc::new(tell));
        let (sender, messages) = channel();
        let mut client = Client {
            place: Place::new(data),
            host: host.to_owned(),
            outlet: outlet.clone(),
            used: Arc::default(),
            open: None,
        };
        let thread = thread::spawn(move || {
            client.look();
            for message in messages {
                client.follow(&message);
            }
            client.send(&ToBackground::Close);
        });
        Self { messages: Some(sender), thread: Some(thread), outlet }
    }

    pub fn send(&self, message: ToBackground) {
        if let Some(messages) = &self.messages {
            let _ = messages.send(message);
        }
    }
}

impl Drop for Linked {
    /// Sends the remaining messages. A plugin with a lasting connection continues.
    fn drop(&mut self) {
        self.messages = None;
        let _ = self.thread.take().map(JoinHandle::join);
        self.outlet.close();
    }
}

struct Open {
    stream: Arc<Stream>,
    is_lost: Arc<AtomicBool>,
}

struct Client {
    place: Place,
    host: PathBuf,
    outlet: Outlet,
    /// The plugins that the window uses.
    used: Arc<Mutex<BTreeSet<String>>>,
    open: Option<Open>,
}

impl Client {
    fn look(&mut self) {
        if self.place.is_running()
            && let Ok(link) = self.place.connect()
        {
            for plugin in link.waiting.clone() {
                self.outlet.tell(Event::PluginWaits { plugin });
            }
            self.open(link);
        }
    }

    /// Forwards the messages of the background host on another thread.
    fn open(&mut self, link: Link) {
        let (stream, is_lost) = (Arc::new(link.stream), Arc::new(AtomicBool::new(false)));
        self.open = Some(Open { stream: Arc::clone(&stream), is_lost: Arc::clone(&is_lost) });
        let (outlet, used) = (self.outlet.clone(), Arc::clone(&self.used));
        thread::spawn(move || {
            let mut reader = BufReader::new(&*stream);
            while let Ok(Some(message)) = read(&mut reader) {
                match message {
                    FromBackground::Hello { .. } => {}
                    FromBackground::Message { plugin, body } => {
                        outlet.tell(Event::FromPlugin { plugin, message: body });
                    }
                    FromBackground::Ended { plugin, reason } => {
                        used.lock().unwrap_or_else(PoisonError::into_inner).remove(&plugin);
                        outlet.tell(Event::PluginEnded { plugin, reason });
                    }
                }
            }
            is_lost.store(true, Ordering::Release);
            let lost = std::mem::take(&mut *used.lock().unwrap_or_else(PoisonError::into_inner));
            for plugin in lost {
                let reason = "The background host has exited".into();
                outlet.tell(Event::PluginEnded { plugin, reason });
            }
        });
    }

    /// Sends a message. The first plugin starts the background host.
    fn follow(&mut self, message: &ToBackground) {
        if let ToBackground::Attach { plugin, .. } = message {
            if let Err(error) = self.connect() {
                let reason = format!("The background host did not start: {error}");
                return self.outlet.tell(Event::PluginEnded { plugin: plugin.clone(), reason });
            }
            self.used.lock().unwrap_or_else(PoisonError::into_inner).insert(plugin.clone());
        }
        self.send(message);
    }

    fn connect(&mut self) -> io::Result<()> {
        self.open.take_if(|open| open.is_lost.load(Ordering::Acquire));
        if self.open.is_none() {
            let link = self.place.connect_or_start(&self.host)?;
            self.open(link);
        }
        Ok(())
    }

    /// Sends a message. The thread of the reader reports a lost connection.
    fn send(&self, message: &ToBackground) {
        if let Some(open) = &self.open {
            let _ = write(&mut &*open.stream, message);
        }
    }
}
