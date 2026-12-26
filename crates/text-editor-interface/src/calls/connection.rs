//! The connections of a plugin to servers through the editor.

use std::fmt;

use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

use super::Calls;
use crate::{Call, ConnectionId, Security};

/// The first ID of [`Calls::connect`]. A plugin can use smaller ones for its own connections.
pub(super) const FIRST: u32 = 1 << 31;

/// Data from a server, or the end of its connection with a reason for the user.
pub(super) type Event = Result<Vec<u8>, Option<String>>;

/// A connection to a server. It closes if this is dropped.
pub struct Connection<'a> {
    calls: &'a Calls,
    id: ConnectionId,
    events: UnboundedReceiver<Event>,
}

impl Connection<'_> {
    /// Sends data, and waits until the system has accepted it.
    pub async fn send(&self, data: Vec<u8>) -> Result<(), String> {
        self.calls.call(Call::Send { connection: self.id, data }).await.map(drop)
    }

    /// Returns the next data, or `None` after the end. If the caller drops the future, nothing is
    /// lost.
    pub async fn receive(&mut self) -> Result<Option<Vec<u8>>, String> {
        match self.events.recv().await {
            Some(Ok(data)) => Ok(Some(data)),
            Some(Err(Some(reason))) => Err(reason),
            Some(Err(None)) | None => Ok(None),
        }
    }
}

impl fmt::Debug for Connection<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Connection({})", self.id.0)
    }
}

impl Drop for Connection<'_> {
    fn drop(&mut self) {
        self.calls.connections.borrow_mut().remove(&self.id);
        self.calls.send(Call::Disconnect { connection: self.id });
    }
}

impl Calls {
    /// Opens a connection. The error is a reason for the user.
    pub async fn connect(
        &self,
        host: String,
        port: u16,
        security: Security,
    ) -> Result<Connection<'_>, String> {
        let id = ConnectionId(self.next_connection.get());
        self.next_connection.set(id.0.checked_add(1).unwrap_or(FIRST));
        let (sender, events) = unbounded_channel();
        self.connections.borrow_mut().insert(id, sender);
        // The connection closes with this, also if the caller drops the future.
        let connection = Connection { calls: self, id, events };
        self.call(Call::Connect { connection: id, host, port, security }).await?;
        Ok(connection)
    }
}
