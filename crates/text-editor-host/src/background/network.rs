//! The connections of one plugin to servers. The host does the TLS, because only it has the
//! certificates that the system trusts.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::io::{self, ErrorKind};
use std::net::{IpAddr, SocketAddr};
use std::rc::Rc;
use std::time::Duration;

use text_editor_interface::address::{is_near, is_own};
use text_editor_interface::{
    Call, ConnectionId, MOST_CONNECTIONS, MOST_WAITING, Outcome, Problem, RequestId, Security,
    ServiceEvent, ToPlugin,
};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, split};
use tokio::net::{TcpStream, lookup_host};
use tokio::select;
use tokio::sync::Notify;
use tokio::sync::mpsc::{Sender, UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::task::{JoinSet, spawn_local};
use tokio::time::{sleep, timeout};

use super::services::wrong;
use super::tls;

/// The time in which a connection must open.
const OPEN: Duration = Duration::from_secs(30);
/// The time until the next address of a server is tried too.
const NEXT: Duration = Duration::from_millis(300);
/// The number of addresses of a server that are tried.
const MOST_ADDRESSES: usize = 8;
/// The time for the last data in both directions.
const LAST: Duration = Duration::from_secs(5);
/// The size of one part of the received data.
const PART: usize = 16 * 1024;

/// The number of parts that wait for the plugin, from connections and from programs. The next part stays
/// in the system until there is room, so a slow plugin stops the server or the program.
pub const MOST_PARTS: usize = 64;

/// The first port that a plugin can choose. The system keeps the ports before it for its own services.
const FIRST_PORT: u16 = 1024;

/// The rights of a plugin that concern connections.
#[derive(Clone, Copy, Debug, Default)]
pub struct Reach {
    /// Whether the plugin can connect to other computers.
    pub network: bool,
    /// Whether it can connect to programs on this computer.
    pub local: bool,
    /// Whether other computers can connect to it.
    pub incoming: bool,
}

impl Reach {
    /// Whether the plugin can send something to an address. A plugin with incoming connections gets
    /// addresses from strangers, so it also needs `local` for the local network.
    pub fn has(self, address: IpAddr) -> bool {
        if is_own(address) {
            self.local
        } else {
            self.network && (self.local || !self.incoming || !is_near(address))
        }
    }

    /// Whether the plugin can wait for connections at a port.
    pub const fn can_listen(self, port: u16) -> bool {
        self.incoming && (port == 0 || port >= FIRST_PORT)
    }

    /// Whether the plugin can use UDP. Every computer that gets a message can answer, so this needs
    /// the rights for both directions.
    pub const fn has_udp(self) -> bool {
        self.incoming && (self.network || self.local)
    }

    /// Whether the plugin can receive something from an address.
    pub fn accepts(self, address: IpAddr) -> bool {
        self.incoming && (self.local || !is_own(address))
    }
}

/// The state of a connection for both sides.
#[derive(Debug, Default)]
struct Shared {
    is_open: Cell<bool>,
    /// The number of bytes that are not sent yet.
    waiting: Cell<usize>,
    closed: Notify,
}

#[derive(Debug)]
struct Connection {
    shared: Rc<Shared>,
    /// The queue ends when the plugin closes the connection.
    data: UnboundedSender<(RequestId, Vec<u8>)>,
}

type Connections = Rc<RefCell<HashMap<ConnectionId, Connection>>>;

/// Runs the calls about connections on tasks of the current thread.
#[derive(Debug)]
pub struct Network {
    reach: Reach,
    /// All outcomes and events have the same queue, so they arrive in order.
    plugin: Sender<ToPlugin>,
    connections: Connections,
}

impl Network {
    pub fn new(reach: Reach, plugin: Sender<ToPlugin>) -> Self {
        Self { reach, plugin, connections: Connections::default() }
    }

    pub fn run(&self, request: RequestId, call: Call) {
        let result = match call {
            Call::Connect { connection, host, port, security } => {
                match self.connect(request, connection, host, port, security) {
                    Ok(()) => return,
                    Err(reason) => Err(Problem::Failed(reason.into())),
                }
            }
            Call::Send { connection, data } => match self.send(request, connection, data) {
                Ok(()) => return,
                Err(reason) => Err(Problem::Failed(reason.into())),
            },
            Call::Disconnect { connection } => {
                let connection = self.connections.borrow_mut().remove(&connection);
                if let Some(connection) = connection {
                    connection.shared.closed.notify_one();
                }
                Ok(Outcome::Done)
            }
            _ => wrong(),
        };
        let plugin = self.plugin.clone();
        spawn_local(async move { plugin.send(ToPlugin::Replied { request, result }).await });
    }

    fn connect(
        &self,
        request: RequestId,
        id: ConnectionId,
        host: String,
        port: u16,
        security: Security,
    ) -> Result<(), &'static str> {
        let mut connections = self.connections.borrow_mut();
        if connections.contains_key(&id) {
            return Err("The plugin already has this connection");
        }
        if connections.len() >= MOST_CONNECTIONS {
            return Err("The plugin has too many connections");
        }
        let shared = Rc::new(Shared::default());
        let (data, queue) = unbounded_channel();
        connections.insert(id, Connection { shared: Rc::clone(&shared), data });
        let task = Task {
            id,
            shared,
            plugin: self.plugin.clone(),
            connections: Rc::clone(&self.connections),
        };
        let reach = self.reach;
        spawn_local(async move {
            let opened = select! {
                opened = open(reach, &host, port, security) => opened,
                () = task.shared.closed.notified() => return task.reply(request, canceled()).await,
            };
            match opened {
                Ok(stream) => {
                    task.shared.is_open.set(true);
                    task.reply(request, Ok(Outcome::Done)).await;
                    task.transfer(stream, queue).await;
                }
                Err(problem) => {
                    task.forget();
                    task.reply(request, Err(problem)).await;
                }
            }
        });
        Ok(())
    }

    fn send(
        &self,
        request: RequestId,
        id: ConnectionId,
        data: Vec<u8>,
    ) -> Result<(), &'static str> {
        let connections = self.connections.borrow();
        let connection = connections.get(&id).filter(|connection| connection.shared.is_open.get());
        let connection = connection.ok_or(ENDED)?;
        let waiting = connection.shared.waiting.get().saturating_add(data.len());
        if waiting > MOST_WAITING {
            return Err("Too much data waits for the server");
        }
        connection.shared.waiting.set(waiting);
        connection.data.send((request, data)).map_err(|_| ENDED)
    }
}

const ENDED: &str = "The connection is not open";

fn canceled() -> Result<Outcome, Problem> {
    Err(Problem::Failed("The connection was canceled".into()))
}

/// The side that has ended a connection.
enum End {
    /// The server or the network, with the reason if there is one.
    Server(Option<String>),
    Plugin,
}

/// The work for one connection.
struct Task {
    id: ConnectionId,
    shared: Rc<Shared>,
    plugin: Sender<ToPlugin>,
    connections: Connections,
}

impl Task {
    async fn reply(&self, request: RequestId, result: Result<Outcome, Problem>) {
        let _ = self.plugin.send(ToPlugin::Replied { request, result }).await;
    }

    /// Removes the connection. Another one can have its ID already.
    fn forget(&self) {
        let mut connections = self.connections.borrow_mut();
        if connections.get(&self.id).is_some_and(|own| Rc::ptr_eq(&own.shared, &self.shared)) {
            connections.remove(&self.id);
        }
    }

    /// Transfers data until one side closes the connection.
    async fn transfer(
        &self,
        stream: Box<dyn Stream>,
        mut queue: UnboundedReceiver<(RequestId, Vec<u8>)>,
    ) {
        let (mut reader, mut writer) = split(stream);
        let current = Cell::new(None);
        let end = {
            let writing = async {
                while let Some((request, data)) = queue.recv().await {
                    current.set(Some(request));
                    let written = async {
                        writer.write_all(&data).await?;
                        writer.flush().await
                    };
                    if let Err(error) = written.await {
                        return Some(explain(&error));
                    }
                    self.shared.waiting.set(self.shared.waiting.get() - data.len());
                    current.set(None);
                    self.reply(request, Ok(Outcome::Done)).await;
                }
                None
            };
            select! {
                reason = self.receive(&mut reader) => End::Server(reason),
                failed = writing => match failed {
                    Some(reason) => {
                        // The last data of the server can contain the cause.
                        let _ = timeout(LAST, self.receive(&mut reader)).await;
                        End::Server(Some(reason))
                    }
                    None => End::Plugin,
                },
                () = async { self.shared.closed.notified().await; sleep(LAST).await } => End::Plugin,
            }
        };
        self.forget();
        queue.close();
        let mut unsent: Vec<_> = current.take().into_iter().collect();
        while let Some((request, _)) = queue.recv().await {
            unsent.push(request);
        }
        for request in &unsent {
            self.reply(*request, Err(Problem::Failed(ENDED.into()))).await;
        }
        match end {
            End::Server(reason) => {
                let event = ServiceEvent::Disconnected { connection: self.id, reason };
                let _ = self.plugin.send(ToPlugin::Service(event)).await;
            }
            // The system would discard the last sent data if received data were left over.
            End::Plugin if unsent.is_empty() => {
                let mut rest = [0; 1024];
                let _ = timeout(LAST, async {
                    writer.shutdown().await?;
                    while reader.read(&mut rest).await? > 0 {}
                    io::Result::Ok(())
                })
                .await;
            }
            End::Plugin => {}
        }
    }

    /// Forwards the data of the server until its end. Returns the reason if there is one.
    async fn receive(&self, reader: &mut (impl AsyncRead + Unpin)) -> Option<String> {
        let mut part = vec![0; PART];
        loop {
            match reader.read(&mut part).await {
                Ok(0) => return None,
                Ok(count) => {
                    let data = part[..count].to_vec();
                    let event = ServiceEvent::Received { connection: self.id, data };
                    if self.plugin.send(ToPlugin::Service(event)).await.is_err() {
                        return None;
                    }
                }
                // Many servers end TLS without the message for it.
                Err(error) if error.kind() == ErrorKind::UnexpectedEof => return None,
                Err(error) => return Some(explain(&error)),
            }
        }
    }
}

trait Stream: AsyncRead + AsyncWrite + Unpin {}

impl<S: AsyncRead + AsyncWrite + Unpin> Stream for S {}

async fn open(
    reach: Reach,
    host: &str,
    port: u16,
    security: Security,
) -> Result<Box<dyn Stream>, Problem> {
    let failed = |error: io::Error| Problem::Failed(explain(&error));
    // Without this, a plugin could tell a name server something.
    if !reach.network && !reach.local {
        return Err(Problem::NotAllowed);
    }
    let opened = timeout(OPEN, async {
        let addresses = lookup_host((host, port)).await;
        let addresses = addresses
            .map_err(|_| Problem::Failed(format!("The server {host} was not found")))?
            .filter(|address| reach.has(address.ip()));
        let addresses: Vec<_> = addresses.take(MOST_ADDRESSES).collect();
        if addresses.is_empty() {
            return Err(Problem::NotAllowed);
        }
        let stream = reach_one(addresses).await.map_err(failed)?;
        stream.set_nodelay(true).map_err(failed)?;
        Ok(match security {
            Security::Plain => Box::new(stream) as Box<dyn Stream>,
            Security::Tls { trusted } => Box::new(tls::start(stream, host, trusted).await?),
        })
    });
    opened.await.unwrap_or_else(|_| Err(failed(ErrorKind::TimedOut.into())))
}

/// Connects to the first address that accepts. The attempts overlap, because a computer can have an
/// address of a kind that does not work in its network.
async fn reach_one(addresses: Vec<SocketAddr>) -> io::Result<TcpStream> {
    let mut attempts = JoinSet::new();
    for (index, address) in (0..).zip(addresses) {
        attempts.spawn(async move {
            sleep(NEXT * index).await;
            TcpStream::connect(address).await
        });
    }
    let mut result = Err(ErrorKind::NotFound.into());
    while let Some(attempt) = attempts.join_next().await {
        result = attempt.map_err(io::Error::other)?;
        if result.is_ok() {
            break;
        }
    }
    result
}

/// Returns the reason for the user.
pub fn explain(error: &io::Error) -> String {
    match error.kind() {
        ErrorKind::ConnectionRefused => "The server refused the connection".into(),
        ErrorKind::ConnectionReset | ErrorKind::ConnectionAborted | ErrorKind::BrokenPipe => {
            "The connection was interrupted".into()
        }
        ErrorKind::TimedOut => "The server did not respond".into(),
        ErrorKind::HostUnreachable | ErrorKind::NetworkUnreachable => {
            "The server cannot be reached".into()
        }
        ErrorKind::UnexpectedEof => "The server closed the connection".into(),
        _ => error.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stranger_cannot_name_an_address_of_the_local_network() {
        let far = ["149.154.167.50", "2606:4700::1111", "::ffff:8.8.8.8"];
        let near = ["192.168.1.2", "fe80::1", "fd00::1", "::ffff:10.0.0.1", "239.255.255.250"];
        let own = ["127.0.0.1", "::1", "0.0.0.0", "::", "::ffff:127.0.0.1", "64:ff9b::7f00:1"];
        let test = |network, local, incoming| {
            let reach = Reach { network, local, incoming };
            [&far[..], &near, &own].map(|addresses| {
                let mut each = addresses.iter().map(|address| reach.has(address.parse().unwrap()));
                let first = each.next().unwrap();
                assert!(each.all(|one| one == first), "{addresses:?}");
                first
            })
        };
        assert_eq!(test(true, false, false), [true, true, false]);
        assert_eq!(test(false, true, false), [false, false, true]);
        assert_eq!(test(true, false, true), [true, false, false]);
        assert_eq!(test(true, true, true), [true, true, true]);
        assert_eq!(test(false, false, true), [false, false, false]);
    }

    #[test]
    fn a_plugin_accepts_the_local_network_but_not_this_computer() {
        let reach = Reach { incoming: true, ..Reach::default() };
        let accepts = |reach: Reach, address: &str| reach.accepts(address.parse().unwrap());
        for address in ["8.8.8.8", "192.168.1.2", "fd00::1"] {
            assert!(accepts(reach, address), "{address}");
            assert!(!accepts(Reach { network: true, ..Reach::default() }, address), "{address}");
        }
        assert!(!accepts(reach, "127.0.0.1"));
        assert!(accepts(Reach { local: true, ..reach }, "127.0.0.1"));
        assert_eq!(
            [0, 80, 1023, 1024].map(|port| reach.can_listen(port)),
            [true, false, false, true]
        );
    }
}
