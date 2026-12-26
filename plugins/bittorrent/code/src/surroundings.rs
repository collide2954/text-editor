//! The network, the files and the place for the progress of the client. The tests have their own ones.

use std::net::SocketAddr;

use bytes::Bytes;
use tokio::io::{AsyncRead, AsyncWrite};

use crate::hash::InfoHash;
use crate::layout::Part;
use crate::shared::{Opened, Place};

/// The network. The future of `accept` and of `receive` can be dropped without a loss.
pub trait Net {
    type Stream: AsyncRead + AsyncWrite + Unpin;
    type Secure: AsyncRead + AsyncWrite + Unpin;

    /// Returns the port for connections and messages from others.
    fn port(&self) -> u16;

    fn connect(&self, address: SocketAddr) -> impl Future<Output = Result<Self::Stream, String>>;

    /// Opens an encrypted connection.
    fn secure(&self, host: &str, port: u16) -> impl Future<Output = Result<Self::Secure, String>>;

    /// Waits for a connection from another computer.
    fn accept(&self) -> impl Future<Output = (Self::Stream, SocketAddr)>;

    fn resolve(
        &self,
        host: &str,
        port: u16,
    ) -> impl Future<Output = Result<Vec<SocketAddr>, String>>;

    /// Sends a message over UDP, which can be lost.
    fn send(&self, to: SocketAddr, message: &[u8]) -> impl Future<Output = ()>;

    /// Waits for a message over UDP.
    fn receive(&self) -> impl Future<Output = (SocketAddr, Bytes)>;
}

/// The files of the torrents.
pub trait Disk {
    /// Opens the files of a torrent. New files appear only when the client writes them.
    fn open(&self, hash: InfoHash, place: Place) -> impl Future<Output = Result<Opened, String>>;

    /// Reads a part of a file. An answer that is too short is an error.
    fn read(&self, hash: InfoHash, part: Part) -> impl Future<Output = Result<Bytes, String>>;

    fn write(
        &self,
        hash: InfoHash,
        part: Part,
        content: Bytes,
    ) -> impl Future<Output = Result<(), String>>;

    /// Moves a file to its final name, and creates it if it is empty.
    fn finish(&self, hash: InfoHash, file: usize) -> impl Future<Output = Result<(), String>>;

    /// Waits until everything is safe on the disk.
    fn sync(&self, hash: InfoHash) -> impl Future<Output = Result<(), String>>;

    /// Closes the files after the same as `sync`.
    fn leave(&self, hash: InfoHash) -> impl Future<Output = ()>;

    /// Deletes the files that belong to the torrent, and the folders that are empty then.
    fn delete(&self, hash: InfoHash, place: Place) -> impl Future<Output = Result<(), String>>;
}

/// Values that are there again after a restart.
pub trait Keep {
    fn load(&self, name: &str) -> impl Future<Output = Option<Vec<u8>>>;

    fn save(&self, name: &str, value: Bytes) -> impl Future<Output = Result<(), String>>;

    fn erase(&self, name: &str) -> impl Future<Output = ()>;
}
