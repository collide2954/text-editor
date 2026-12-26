//! Connects the client with the network, the files and the clock.

use std::cell::RefCell;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::pin::Pin;
use std::time::Duration;

use bytes::{Bytes, BytesMut};
use futures_util::StreamExt as _;
use futures_util::stream::FuturesUnordered;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::select;
use tokio::sync::Notify;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::time::{Instant, sleep_until, timeout};

use crate::client::Client;
use crate::hash::InfoHash;
use crate::http;
use crate::layout::Part;
use crate::picker::Key;
use crate::shared::{Action, Place, Report};
use crate::surroundings::{Disk, Keep, Net};

/// The number of bytes that the client reads from a connection at once.
const READ: usize = 64 * 1024;
/// The number of bytes that go to a connection or a file at once.
const WRITE: usize = 128 * 1024;
const WRITE_FILE: usize = 1024 * 1024;
/// The time for a connection, and for a peer that takes no bytes.
const CONNECT: Duration = Duration::from_secs(15);
const STUCK: Duration = Duration::from_mins(1);
/// The time for the last messages to the trackers.
const FAREWELL: Duration = Duration::from_secs(3);
/// The time for the last writes to the disk.
const LAST_WRITES: Duration = Duration::from_secs(30);

type Task<'a> = Pin<Box<dyn Future<Output = ()> + 'a>>;

/// A task for the files of a torrent. Its tasks are done in their order.
enum FileTask {
    Open(Place),
    Read { piece: u32, begin: u32, parts: Vec<Part> },
    Write { piece: u32, parts: Vec<(Part, Bytes)> },
    Finish(usize),
    Leave,
    Delete(Place),
}

enum KeepTask {
    Save { name: String, value: Bytes, after: Option<InfoHash> },
    Erase(String),
}

/// The client with its clock.
#[derive(Debug)]
pub struct Engine {
    client: RefCell<Client>,
    start: Instant,
    /// Wakes the engine after the client has got something to do.
    wake: Notify,
    is_ending: RefCell<bool>,
}

/// The parts of the engine that do the work of the client.
struct Workers<'a, N, D> {
    net: &'a N,
    disk: &'a D,
    tasks: FuturesUnordered<Task<'a>>,
    /// The tasks that have to end before the engine does.
    last: FuturesUnordered<Task<'a>>,
    peers: HashMap<Key, UnboundedSender<Bytes>>,
    files: HashMap<InfoHash, UnboundedSender<FileTask>>,
    values: Option<UnboundedSender<KeepTask>>,
}

impl<N, D> Workers<'_, N, D> {
    fn keep(&self, task: KeepTask) {
        if let Some(values) = &self.values {
            // The task that saves the values ends after this channel.
            let _ = values.send(task);
        }
    }
}

impl Engine {
    pub fn new(client: Client) -> Self {
        let (start, wake) = (Instant::now(), Notify::new());
        Self { client: client.into(), start, wake, is_ending: false.into() }
    }

    /// Returns the time since the start.
    pub fn now(&self) -> Duration {
        self.start.elapsed()
    }

    /// Lets the client do something.
    pub fn act<T>(&self, act: impl FnOnce(&mut Client, Duration) -> T) -> T {
        let result = act(&mut self.client.borrow_mut(), self.now());
        self.wake.notify_one();
        result
    }

    /// Reads something from the client.
    pub fn look<T>(&self, look: impl FnOnce(&Client) -> T) -> T {
        look(&self.client.borrow())
    }

    /// Ends the client. [`Engine::run`] returns when the progress is saved.
    pub fn end(&self) {
        *self.is_ending.borrow_mut() = true;
        self.act(Client::end);
    }

    /// Continues the torrents of the last start.
    pub async fn restore(&self, keep: &impl Keep) {
        let list = keep.load(Client::LIST).await.unwrap_or_default();
        let mut values = HashMap::new();
        for name in Client::saved_names(&list) {
            if let Some(value) = keep.load(&name).await {
                values.insert(name, value);
            }
        }
        values.insert(Client::LIST.to_owned(), list);
        self.act(|client, now| client.restore(|name| values.remove(name), now));
    }

    /// Does what the client needs until [`Engine::end`].
    pub async fn run(
        &self,
        net: &impl Net,
        disk: &impl Disk,
        keep: &impl Keep,
        mut report: impl FnMut(Report),
    ) {
        let (values, waiting) = unbounded_channel();
        let mut workers = Workers {
            net,
            disk,
            tasks: FuturesUnordered::new(),
            last: FuturesUnordered::new(),
            peers: HashMap::new(),
            files: HashMap::new(),
            values: Some(values),
        };
        workers.last.push(Box::pin(keep_values(disk, keep, waiting, self)));
        loop {
            while let Some(action) = self.next() {
                self.start(&mut workers, action, &mut report);
            }
            if *self.is_ending.borrow() {
                break;
            }
            let deadline = self.look(Client::timeout).map(|time| self.start + time);
            let clock = async {
                match deadline {
                    Some(deadline) => sleep_until(deadline).await,
                    None => std::future::pending().await,
                }
            };
            select! {
                () = self.wake.notified() => {}
                Some(()) = workers.tasks.next() => {}
                Some(()) = workers.last.next() => {}
                (stream, address) = net.accept() => {
                    if let Some(key) = self.act(|client, now| client.accept(address, now)) {
                        let (sender, bytes) = unbounded_channel();
                        workers.peers.insert(key, sender);
                        workers.tasks.push(Box::pin(self.exchange(key, stream, bytes)));
                    }
                }
                (from, bytes) = net.receive() => {
                    self.act(|client, now| client.datagram(from, &bytes, now));
                }
                () = clock => self.act(Client::work),
            }
        }
        self.finish(workers, &mut report).await;
    }

    fn next(&self) -> Option<Action> {
        self.client.borrow_mut().next_action()
    }

    /// Waits for the last messages and for everything that goes to the disk.
    async fn finish<'a, N: Net, D: Disk>(
        &'a self,
        mut workers: Workers<'a, N, D>,
        report: &mut impl FnMut(Report),
    ) {
        let farewell = async {
            loop {
                while let Some(action) = self.next() {
                    self.start(&mut workers, action, report);
                }
                select! {
                    next = workers.tasks.next() => if next.is_none() { return },
                    Some(()) = workers.last.next() => {}
                    (from, bytes) = workers.net.receive() => {
                        self.act(|client, now| client.datagram(from, &bytes, now));
                    }
                }
            }
        };
        let _ = timeout(FAREWELL, farewell).await;
        workers.files.clear();
        workers.values = None;
        let _ = timeout(LAST_WRITES, async { while workers.last.next().await.is_some() {} }).await;
    }

    /// Starts something that the client needs.
    fn start<'a, N: Net, D: Disk>(
        &'a self,
        workers: &mut Workers<'a, N, D>,
        action: Action,
        report: &mut impl FnMut(Report),
    ) {
        let net = workers.net;
        match action {
            Action::Connect { key, address } => {
                let (sender, bytes) = unbounded_channel();
                workers.peers.insert(key, sender);
                workers.tasks.push(Box::pin(self.connect(net, key, address, bytes)));
            }
            Action::Send { key, bytes } => {
                if let Some(peer) = workers.peers.get(&key) {
                    // The task of a connection that has ended tells it to the client.
                    let _ = peer.send(bytes);
                }
            }
            Action::Close { key } => drop(workers.peers.remove(&key)),
            Action::Datagram { to, bytes } => {
                workers.tasks.push(Box::pin(async move { net.send(to, &bytes).await }));
            }
            Action::Resolve { job, host, port } => workers.tasks.push(Box::pin(async move {
                let result = timeout(CONNECT, net.resolve(&host, port)).await;
                let result = result.unwrap_or_else(|_| Err("The name was not found".into()));
                self.act(|client, now| client.resolved(job, result, now));
            })),
            Action::Fetch { job, url } => workers.tasks.push(Box::pin(async move {
                let filter = self.look(Client::filter);
                let result = http::get(net, filter, url).await;
                self.act(|client, now| client.fetched(job, result, now));
            })),
            Action::Open { hash, place } => self.file(workers, hash, FileTask::Open(place)),
            Action::Read { hash, piece, begin, parts } => {
                self.file(workers, hash, FileTask::Read { piece, begin, parts });
            }
            Action::Write { hash, piece, parts } => {
                self.file(workers, hash, FileTask::Write { piece, parts });
            }
            Action::Finish { hash, file } => self.file(workers, hash, FileTask::Finish(file)),
            Action::Leave { hash } => self.file(workers, hash, FileTask::Leave),
            Action::Delete { hash, place } => {
                self.file(workers, hash, FileTask::Delete(place));
                workers.files.remove(&hash);
            }
            Action::Save { name, value, after } => {
                workers.keep(KeepTask::Save { name, value, after });
            }
            Action::Erase { name } => workers.keep(KeepTask::Erase(name)),
            Action::Report(one) => report(one),
        }
        // A connection that has ended does not need its channel.
        if workers.peers.len() > 2 * workers.tasks.len() + 16 {
            workers.peers.retain(|_, peer| !peer.is_closed());
        }
    }

    /// Sends a task to the worker for the files of a torrent.
    fn file<'a, N, D: Disk>(
        &'a self,
        workers: &mut Workers<'a, N, D>,
        hash: InfoHash,
        task: FileTask,
    ) {
        let disk = workers.disk;
        let last = &workers.last;
        let sender = workers.files.entry(hash).or_insert_with(|| {
            let (sender, tasks) = unbounded_channel();
            last.push(Box::pin(self.use_files(disk, hash, tasks)));
            sender
        });
        let _ = sender.send(task);
    }

    /// Does the tasks for the files of a torrent.
    async fn use_files(
        &self,
        disk: &impl Disk,
        hash: InfoHash,
        mut tasks: UnboundedReceiver<FileTask>,
    ) {
        while let Some(task) = tasks.recv().await {
            match task {
                FileTask::Open(place) => {
                    let result = disk.open(hash, place).await;
                    self.act(|client, now| client.opened(hash, result, now));
                }
                FileTask::Read { piece, begin, parts } => {
                    let result = read(disk, hash, parts).await;
                    self.act(|client, now| client.read(hash, (piece, begin), result, now));
                }
                FileTask::Write { piece, parts } => {
                    let result = write(disk, hash, parts).await;
                    self.act(|client, now| client.written(hash, piece, result, now));
                }
                FileTask::Finish(file) => {
                    if let Err(message) = disk.finish(hash, file).await {
                        self.act(|client, now| client.fail(hash, message, now));
                    }
                }
                FileTask::Leave => disk.leave(hash).await,
                FileTask::Delete(place) => {
                    if let Err(message) = disk.delete(hash, place).await {
                        self.act(|client, _| client.complain(hash, message));
                    }
                }
            }
        }
    }

    async fn connect(
        &self,
        net: &impl Net,
        key: Key,
        address: SocketAddr,
        bytes: UnboundedReceiver<Bytes>,
    ) {
        if let Ok(Ok(stream)) = timeout(CONNECT, net.connect(address)).await {
            self.act(|client, now| client.connected(key, now));
            self.exchange(key, stream, bytes).await;
        } else {
            self.act(|client, now| client.closed(key, now));
        }
    }

    /// Moves the bytes of a connection until one side ends it.
    async fn exchange<S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin>(
        &self,
        key: Key,
        stream: S,
        mut bytes: UnboundedReceiver<Bytes>,
    ) {
        let (mut from, mut to) = tokio::io::split(stream);
        let reading = async {
            let mut buffer = BytesMut::with_capacity(READ);
            while let Ok(1..) = from.read_buf(&mut buffer).await {
                self.act(|client, now| client.received(key, &buffer, now));
                buffer.clear();
                buffer.reserve(READ);
            }
        };
        let writing = async {
            let mut buffer = BytesMut::new();
            while let Some(first) = bytes.recv().await {
                buffer.extend_from_slice(&first);
                // Many messages are small.
                while buffer.len() < WRITE
                    && let Ok(next) = bytes.try_recv()
                {
                    buffer.extend_from_slice(&next);
                }
                let Ok(Ok(())) = timeout(STUCK, to.write_all(&buffer)).await else { return };
                let count = buffer.len() as u64;
                buffer.clear();
                self.act(|client, now| client.sent(key, count, now));
            }
            let _ = timeout(STUCK, to.shutdown()).await;
        };
        select! {
            () = reading => {}
            () = writing => {}
        }
        self.act(|client, now| client.closed(key, now));
    }
}

/// Reads a part of a piece, which can be in several files.
async fn read(disk: &impl Disk, hash: InfoHash, parts: Vec<Part>) -> Result<Bytes, String> {
    let mut content = BytesMut::new();
    let is_single = parts.len() == 1;
    for part in parts {
        if part.file.is_none() {
            content.resize(content.len() + part.length as usize, 0);
            continue;
        }
        let bytes = disk.read(hash, part).await?;
        if bytes.len() != part.length as usize {
            return Err("A file of the torrent is too short".into());
        }
        if is_single {
            return Ok(bytes);
        }
        content.extend_from_slice(&bytes);
    }
    Ok(content.freeze())
}

async fn write(disk: &impl Disk, hash: InfoHash, parts: Vec<(Part, Bytes)>) -> Result<(), String> {
    for (mut part, mut content) in parts {
        while !content.is_empty() {
            let bytes = content.split_to(content.len().min(WRITE_FILE));
            part.length = u32::try_from(bytes.len()).unwrap_or(0);
            disk.write(hash, part, bytes).await?;
            part.start += u64::from(part.length);
        }
    }
    Ok(())
}

/// Saves the values of the client in their order.
async fn keep_values(
    disk: &impl Disk,
    keep: &impl Keep,
    mut tasks: UnboundedReceiver<KeepTask>,
    engine: &Engine,
) {
    while let Some(task) = tasks.recv().await {
        match task {
            KeepTask::Save { name, value, after } => {
                // The value names only pieces that are already written.
                let result = match after {
                    Some(hash) => disk.sync(hash).await,
                    None => Ok(()),
                };
                let result = if result.is_ok() { keep.save(&name, value).await } else { result };
                if let (Err(message), Some(hash)) = (result, after) {
                    engine.act(|client, _| client.complain(hash, message));
                }
            }
            KeepTask::Erase(name) => keep.erase(&name).await,
        }
    }
}
