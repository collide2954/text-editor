//! The network of the computer.

use std::io::ErrorKind;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::rc::Rc;

use bytes::{Bytes, BytesMut};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio::select;

use crate::editor::{Connections, Secure};
use crate::surroundings::Net;

/// The first port that the client tries, and the number of ports after it.
const PORT: u16 = 51_413;
const PORTS: u16 = 10;
/// The largest message over UDP that has a meaning for the client, in bytes.
const DATAGRAM: usize = 4096;

/// The sockets for connections and messages from other computers.
#[derive(Debug)]
pub struct Sockets {
    port: u16,
    listeners: Vec<TcpListener>,
    v4: Option<UdpSocket>,
    v6: Option<UdpSocket>,
    /// The connections with TLS, if the editor provides them.
    secure: Option<Rc<Connections>>,
}

impl Sockets {
    /// Opens the sockets. If others already use the port, the next one is tried. A client without
    /// sockets can still open connections by itself.
    pub async fn open() -> Self {
        for port in (PORT..=PORT + PORTS).chain([0]) {
            let listener = match TcpListener::bind((Ipv4Addr::UNSPECIFIED, port)).await {
                Ok(listener) => listener,
                Err(error) if error.kind() == ErrorKind::AddrInUse => continue,
                Err(_) => break,
            };
            let port = listener.local_addr().map_or(port, |address| address.port());
            let Ok(v4) = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, port)).await else { continue };
            // Not every computer has addresses of version 6.
            let other = TcpListener::bind((Ipv6Addr::UNSPECIFIED, port)).await.ok();
            let v6 = UdpSocket::bind((Ipv6Addr::UNSPECIFIED, port)).await.ok();
            let listeners = [Some(listener), other].into_iter().flatten().collect();
            return Self { port, listeners, v4: Some(v4), v6, secure: None };
        }
        Self { port: PORT, listeners: Vec::new(), v4: None, v6: None, secure: None }
    }

    /// Uses the encrypted connections of the editor.
    #[must_use]
    pub fn with(self, secure: Rc<Connections>) -> Self {
        Self { secure: Some(secure), ..self }
    }

    /// Whether the client can reach this computer and the local network. The rights are only in
    /// the editor, which refuses each message without the right.
    pub async fn is_local_allowed(&self) -> bool {
        let to = SocketAddr::from((Ipv4Addr::LOCALHOST, self.port));
        match &self.v4 {
            Some(socket) => socket.send_to(b"", to).await.is_ok(),
            None => false,
        }
    }

    /// Whether other computers can reach the client, if nothing between them is in the way.
    pub const fn is_open(&self) -> bool {
        !self.listeners.is_empty()
    }
}

/// Waits for a connection. A client without a socket waits forever.
async fn accept(listener: Option<&TcpListener>) -> (TcpStream, SocketAddr) {
    let Some(listener) = listener else { return std::future::pending().await };
    loop {
        match listener.accept().await {
            Ok(connection) => return connection,
            // There are too many connections, or this one has already ended.
            Err(_) => tokio::time::sleep(std::time::Duration::from_millis(100)).await,
        }
    }
}

async fn receive(socket: Option<&UdpSocket>) -> (SocketAddr, Bytes) {
    let Some(socket) = socket else { return std::future::pending().await };
    let mut buffer = BytesMut::zeroed(DATAGRAM);
    loop {
        // An error is about a message to a computer that does not listen.
        if let Ok((length, from)) = socket.recv_from(&mut buffer).await {
            buffer.truncate(length);
            return (from, buffer.freeze());
        }
        tokio::task::yield_now().await;
    }
}

impl Net for Sockets {
    type Stream = TcpStream;
    type Secure = Secure;

    fn port(&self) -> u16 {
        self.port
    }

    async fn connect(&self, address: SocketAddr) -> Result<TcpStream, String> {
        TcpStream::connect(address).await.map_err(|error| match error.kind() {
            ErrorKind::ConnectionRefused => "The connection was refused".into(),
            _ => "The connection was not possible".into(),
        })
    }

    async fn secure(&self, host: &str, port: u16) -> Result<Secure, String> {
        let secure = self.secure.as_ref().ok_or("An encrypted connection is not possible")?;
        secure.connect(host, port).await
    }

    async fn accept(&self) -> (TcpStream, SocketAddr) {
        select! {
            connection = accept(self.listeners.first()) => connection,
            connection = accept(self.listeners.get(1)) => connection,
        }
    }

    async fn resolve(&self, host: &str, port: u16) -> Result<Vec<SocketAddr>, String> {
        let addresses = match host.parse::<IpAddr>() {
            Ok(address) => vec![address],
            Err(_) => look_up(host).await.ok_or("The name was not found")?,
        };
        Ok(addresses.into_iter().map(|address| SocketAddr::new(address, port)).collect())
    }

    async fn send(&self, to: SocketAddr, message: &[u8]) {
        let socket = if to.is_ipv4() { &self.v4 } else { &self.v6 };
        if let Some(socket) = socket {
            // The answer is missing if the message is lost, too.
            let _ = socket.send_to(message, to).await;
        }
    }

    async fn receive(&self) -> (SocketAddr, Bytes) {
        select! {
            message = receive(self.v4.as_ref()) => message,
            message = receive(self.v6.as_ref()) => message,
        }
    }
}

#[cfg(not(target_os = "wasi"))]
async fn look_up(host: &str) -> Option<Vec<IpAddr>> {
    let addresses = tokio::net::lookup_host((host, 0)).await.ok()?;
    Some(addresses.map(|address| address.ip()).collect())
}

/// Looks up a name without stopping everything else, which the function of the standard library does.
#[cfg(target_os = "wasi")]
async fn look_up(host: &str) -> Option<Vec<IpAddr>> {
    use std::time::Duration;

    use wasip2::sockets::instance_network::instance_network;
    use wasip2::sockets::ip_name_lookup::resolve_addresses;
    use wasip2::sockets::network::{ErrorCode, IpAddress};

    let stream = resolve_addresses(&instance_network(), host).ok()?;
    let mut addresses = Vec::new();
    loop {
        match stream.resolve_next_address() {
            Ok(Some(IpAddress::Ipv4(parts))) => addresses.push(<[u8; 4]>::from(parts).into()),
            Ok(Some(IpAddress::Ipv6(parts))) => addresses.push(<[u16; 8]>::from(parts).into()),
            Ok(None) => return Some(addresses),
            Err(ErrorCode::WouldBlock) => tokio::time::sleep(Duration::from_millis(10)).await,
            Err(_) => return Some(addresses).filter(|addresses| !addresses.is_empty()),
        }
    }
}
