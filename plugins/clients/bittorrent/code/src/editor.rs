//! The files, the saved values and the encrypted connections of the client, which the editor provides.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::io;
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll, ready};

use bytes::{Buf as _, Bytes};
use text_editor_interface::{
    Call, Calls, ConnectionId, Folder, LARGEST_PART, Outcome, PlannedFile, Security, SelectedFile,
    ServiceEvent, ToPlugin,
};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

use crate::hash::InfoHash;
use crate::layout::Part;
use crate::shared::{Opened, Place};
use crate::surroundings::{Disk, Keep};

const CLOSED: &str = "The files of the torrent are not open";

/// The files of the torrents in the downloads folder.
#[derive(Debug)]
pub struct Files {
    calls: Rc<Calls>,
    open: RefCell<HashMap<InfoHash, Rc<Own>>>,
}

/// The files of a torrent.
#[derive(Debug)]
struct Own {
    folder: Folder,
    /// The number in the folder for each file of the torrent, without the ones that are ignored.
    numbers: Vec<Option<usize>>,
}

impl Own {
    fn number(&self, file: Option<usize>) -> Result<usize, String> {
        file.and_then(|file| *self.numbers.get(file)?).ok_or_else(|| CLOSED.into())
    }
}

impl Files {
    pub fn new(calls: Rc<Calls>) -> Self {
        Self { calls, open: RefCell::default() }
    }

    fn get(&self, hash: InfoHash) -> Result<Rc<Own>, String> {
        self.open.borrow().get(&hash).cloned().ok_or_else(|| CLOSED.into())
    }

    async fn folder(&self, place: Place) -> Result<Own, String> {
        let (mut files, mut numbers) = (Vec::new(), Vec::new());
        for file in place.files {
            numbers.push((!file.is_ignored).then_some(files.len()));
            if !file.is_ignored {
                let path = if place.has_folder { file.path } else { Vec::new() };
                files.push(PlannedFile { path, size: file.size });
            }
        }
        let is_known = place.known.is_some();
        let name = place.known.unwrap_or(place.name);
        let folder = Folder::open(Rc::clone(&self.calls), name, files, is_known).await?;
        Ok(Own { folder, numbers })
    }
}

impl Disk for Files {
    async fn open(&self, hash: InfoHash, place: Place) -> Result<Opened, String> {
        let own = self.folder(place).await?;
        let opened = own.folder.opened();
        let of = |number: &Option<usize>| number.map(|number| opened.files[number]);
        let files: Vec<_> = own.numbers.iter().map(of).collect();
        let is_finished = |file: &usize| files[*file].is_some_and(|file| file.is_complete);
        let opened = Opened {
            name: opened.name.clone(),
            sizes: files.iter().map(|file| file.and_then(|file| file.size)).collect(),
            finished: (0..files.len()).filter(is_finished).collect(),
            free: opened.free,
        };
        self.open.borrow_mut().insert(hash, Rc::new(own));
        Ok(opened)
    }

    async fn read(&self, hash: InfoHash, part: Part) -> Result<Bytes, String> {
        let own = self.get(hash)?;
        let content = own.folder.read(own.number(part.file)?, part.start, part.length).await?;
        Ok(content.into())
    }

    async fn write(&self, hash: InfoHash, part: Part, content: Bytes) -> Result<(), String> {
        let own = self.get(hash)?;
        own.folder.write(own.number(part.file)?, part.start, content.into()).await
    }

    async fn finish(&self, hash: InfoHash, file: usize) -> Result<(), String> {
        let own = self.get(hash)?;
        own.folder.finish(own.number(Some(file))?).await.map(drop)
    }

    async fn sync(&self, hash: InfoHash) -> Result<(), String> {
        match self.get(hash) {
            Ok(own) => own.folder.sync().await,
            // The files are safe since they were closed.
            Err(_) => Ok(()),
        }
    }

    async fn leave(&self, hash: InfoHash) {
        if let Ok(own) = self.get(hash) {
            // The files stay in the map until then for another `sync`.
            let _ = own.folder.sync().await;
            self.open.borrow_mut().remove(&hash);
        }
    }

    async fn delete(&self, _: InfoHash, place: Place) -> Result<(), String> {
        self.folder(place).await?.folder.delete().await
    }
}

/// Reads a whole file that the user has selected.
pub async fn read_file(calls: &Calls, file: &SelectedFile) -> Result<Vec<u8>, String> {
    let mut content = Vec::new();
    while (content.len() as u64) < file.size() {
        let start = content.len() as u64;
        let length = u32::try_from(LARGEST_PART).unwrap_or(u32::MAX);
        match calls.call(Call::Read { file: file.id(), start, length }).await? {
            Outcome::Content(part) if !part.is_empty() => content.extend(part),
            _ => return Err("The file has changed in the meantime".into()),
        }
    }
    Ok(content)
}

/// The saved values in the folder of the plugin.
#[derive(Debug)]
pub struct Values(pub Rc<Calls>);

impl Keep for Values {
    async fn load(&self, name: &str) -> Option<Vec<u8>> {
        match self.0.call(Call::Load { name: name.to_owned() }).await {
            Ok(Outcome::Loaded(content)) => content,
            _ => None,
        }
    }

    async fn save(&self, name: &str, value: Bytes) -> Result<(), String> {
        let call = Call::Save { name: name.to_owned(), content: value.into() };
        self.0.call(call).await.map(drop)
    }

    async fn erase(&self, name: &str) {
        let _ = self.0.call(Call::Delete { name: name.to_owned() }).await;
    }
}

/// The encrypted connections.
#[derive(Debug)]
pub struct Connections {
    calls: Rc<Calls>,
    last: Cell<u32>,
    open: RefCell<HashMap<ConnectionId, UnboundedSender<Bytes>>>,
}

impl Connections {
    pub fn new(calls: Rc<Calls>) -> Self {
        Self { calls, last: Cell::new(0), open: RefCell::default() }
    }

    /// Opens a connection. The editor checks the address and the certificate.
    pub async fn connect(self: &Rc<Self>, host: &str, port: u16) -> Result<Secure, String> {
        // Late data can arrive under an old number.
        self.last.set(self.last.get() + 1);
        let connection = ConnectionId(self.last.get());
        let (sender, data) = unbounded_channel();
        self.open.borrow_mut().insert(connection, sender);
        let secure = Secure { all: Rc::clone(self), connection, data, rest: Bytes::new() };
        let security = Security::Tls { trusted: None };
        let call = Call::Connect { connection, host: host.to_owned(), port, security };
        self.calls.call(call).await?;
        Ok(secure)
    }

    /// Handles a message about a connection, and returns every other message.
    pub fn receive(&self, message: ToPlugin) -> Option<ToPlugin> {
        match message {
            ToPlugin::Service(ServiceEvent::Received { connection, data }) => {
                if let Some(sender) = self.open.borrow().get(&connection) {
                    let _ = sender.send(data.into());
                }
                None
            }
            ToPlugin::Service(ServiceEvent::Disconnected { connection, .. }) => {
                self.open.borrow_mut().remove(&connection);
                None
            }
            message => Some(message),
        }
    }
}

/// An encrypted connection. It ends when this is dropped.
#[derive(Debug)]
pub struct Secure {
    all: Rc<Connections>,
    connection: ConnectionId,
    data: UnboundedReceiver<Bytes>,
    rest: Bytes,
}

impl AsyncRead for Secure {
    fn poll_read(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        if self.rest.is_empty() {
            self.rest = ready!(self.data.poll_recv(context)).unwrap_or_default();
        }
        let count = self.rest.len().min(buffer.remaining());
        buffer.put_slice(&self.rest[..count]);
        self.rest.advance(count);
        Poll::Ready(Ok(()))
    }
}

impl AsyncWrite for Secure {
    fn poll_write(
        self: Pin<&mut Self>,
        _: &mut Context<'_>,
        data: &[u8],
    ) -> Poll<io::Result<usize>> {
        let (connection, data) = (self.connection, data.to_vec());
        let count = data.len();
        self.all.calls.send(Call::Send { connection, data });
        Poll::Ready(Ok(count))
    }

    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

impl Drop for Secure {
    fn drop(&mut self) {
        self.all.open.borrow_mut().remove(&self.connection);
        self.all.calls.send(Call::Disconnect { connection: self.connection });
    }
}
