//! The code of one plugin in WebAssembly. It can use a connection to the editor and what the user has
//! allowed, and nothing else of the system.

use std::collections::BTreeSet;
use std::io;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::pin::{Pin, pin};
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll};
use std::thread;
use std::time::Duration;

use text_editor_interface::{FromPlugin, QuestionId, ToPlugin, decode, receive, send};
use text_editor_plugin::{Right, hex};
use tokio::io::{AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::select;
use tokio::sync::mpsc::{UnboundedReceiver, channel, unbounded_channel};
use tokio::task::LocalSet;
use tokio::time::{sleep, timeout};
use wasmtime::component::{Component, Linker, ResourceTable};
use wasmtime::{Cache, CacheConfig, Config, Engine, Store, StoreLimits, StoreLimitsBuilder};
use wasmtime_wasi::cli::{IsTerminal, StdoutStream};
use wasmtime_wasi::p2::bindings::Command;
use wasmtime_wasi::sockets::SocketAddrUse;
use wasmtime_wasi::{WasiCtx, WasiCtxView, WasiView};

use super::network::{MOST_PARTS, Reach};
use super::services::Services;

/// The time in which a plugin must end after the end of its input.
const EXIT: Duration = Duration::from_secs(15);
/// The time for the last messages of a plugin that has ended.
const REST: Duration = Duration::from_secs(1);
/// The maximum stack of a plugin in bytes. A parser needs a part of it for each level of its text.
const STACK: usize = 2 * 1024 * 1024;
/// The stack for the functions of the host that a plugin calls.
const HOST_STACK: usize = 1536 * 1024;
/// The maximum memory of a plugin in bytes.
const MEMORY: usize = 1024 * 1024 * 1024;
/// The size in bytes from which the oldest compiled code is deleted.
const COMPILED: u64 = 256 * 1024 * 1024;
/// The number of bytes in the token of a connection.
const TOKEN: usize = 16;
/// The maximum length of the error output that is kept.
const ERRORS: usize = 4096;

/// A message for a plugin, or a file or folder that the user has selected for it.
#[derive(Debug)]
pub enum Order {
    Tell(ToPlugin),
    Select { question: QuestionId, path: String, is_folder: bool },
}

#[derive(Debug)]
pub struct Program {
    pub id: String,
    pub name: String,
    /// The folder for the files of the plugin.
    pub folder: PathBuf,
    pub wasm: Vec<u8>,
    pub rights: BTreeSet<Right>,
    /// The data folder of the host.
    pub data: PathBuf,
    /// The name under which the approvals of the plugin are stored.
    pub holder: String,
    /// The path of this program.
    pub host: PathBuf,
    /// The programs that the plugin can run.
    pub programs: Vec<String>,
}

impl Program {
    pub fn reach(&self) -> Reach {
        let has = |right| self.rights.contains(&right);
        Reach {
            network: has(Right::Network),
            local: has(Right::Local),
            incoming: has(Right::Incoming),
        }
    }
}

/// Returns the store for compiled code, unless its folder cannot be created.
fn cache(folder: &Path) -> Option<Cache> {
    let mut configuration = CacheConfig::new();
    configuration.with_directory(folder).with_files_total_size_soft_limit(COMPILED);
    Cache::new(configuration).ok()
}

/// Compiles and runs the code of the plugins.
#[derive(Clone)]
pub struct Runner {
    engine: Engine,
}

impl Runner {
    /// Keeps the compiled code in `folder`, if there is one, because to compile a large plugin takes
    /// seconds.
    pub fn new(folder: Option<&Path>) -> wasmtime::Result<Self> {
        let mut configuration = Config::new();
        configuration.epoch_interruption(true).cache(folder.and_then(cache));
        configuration.max_wasm_stack(STACK).async_stack_size(STACK + HOST_STACK);
        Ok(Self { engine: Engine::new(&configuration)? })
    }

    /// Returns an error if the code of a plugin needs something that this host does not have.
    pub fn check(&self, wasm: &[u8]) -> wasmtime::Result<()> {
        self.linker()?.instantiate_pre(&Component::new(&self.engine, wasm)?).map(drop)
    }

    fn linker(&self) -> wasmtime::Result<Linker<State>> {
        let mut linker = Linker::new(&self.engine);
        wasmtime_wasi::p2::add_to_linker_async(&mut linker)?;
        Ok(linker)
    }

    /// Interrupts plugins that never wait, so that they notice the end of their input. The other
    /// plugins continue at once.
    pub fn wake(&self) {
        let engine = self.engine.clone();
        thread::spawn(move || {
            for _ in 0..=EXIT.as_secs() + 1 {
                engine.increment_epoch();
                thread::sleep(Duration::from_secs(1));
            }
        });
    }

    /// Runs a plugin until it ends or until its input closes. `tell` gets the body of each message for
    /// the window. Returns the reason for the end.
    pub fn run(
        &self,
        program: &Program,
        orders: UnboundedReceiver<Order>,
        tell: impl Fn(Vec<u8>) + Send + 'static,
    ) -> String {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build();
        let result = runtime.map_err(wasmtime::Error::from).and_then(|runtime| {
            LocalSet::new().block_on(&runtime, self.serve(program, orders, tell))
        });
        let name = &program.name;
        match result {
            Ok(Ok(())) => format!("{name} has ended"),
            Ok(Err(line)) => format!("{name} has ended with an error: {line}"),
            Err(error) => format!("{name} cannot run: {error}"),
        }
    }

    /// Returns the last line of the error output if the plugin has failed.
    async fn serve(
        &self,
        program: &Program,
        orders: UnboundedReceiver<Order>,
        tell: impl Fn(Vec<u8>) + Send + 'static,
    ) -> wasmtime::Result<Result<(), String>> {
        let component = Component::new(&self.engine, &program.wasm)?;
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let mut token = [0; TOKEN];
        getrandom::fill(&mut token).map_err(io::Error::other)?;
        let (token, errors) = (hex(&token), Errors::default());
        let state = State::new(program, listener.local_addr()?, &token, &errors);
        let mut code = pin!(self.execute(&component, state));
        let mut talk = pin!(talk(program, &listener, &token, orders, tell));
        let result = select! {
            result = &mut code => {
                let _ = timeout(REST, &mut talk).await;
                result
            }
            () = &mut talk => match timeout(REST, &mut code).await {
                Ok(result) => result,
                Err(_) => Ok(Err("it did not stop".into())),
            },
        };
        let line = errors.last_line();
        Ok(match result {
            Ok(Ok(())) => Ok(()),
            Ok(Err(reason)) => Err(line.unwrap_or(reason)),
            Err(error) => Err(line.unwrap_or_else(|| error.root_cause().to_string())),
        })
    }

    async fn execute(
        &self,
        component: &Component,
        state: State,
    ) -> wasmtime::Result<Result<(), String>> {
        let linker = self.linker()?;
        let mut store = Store::new(&self.engine, state);
        store.limiter(|state| &mut state.limits);
        store.set_epoch_deadline(1);
        store.epoch_deadline_async_yield_and_update(1);
        let command = Command::instantiate_async(&mut store, component, &linker).await?;
        let result = command.wasi_cli_run().call_run(&mut store).await?;
        Ok(result.map_err(|()| "the reason is not known".into()))
    }
}

/// Forwards the messages between the editor and a plugin. This ends when the plugin closes its
/// connection, or some time after the end of the orders.
async fn talk(
    program: &Program,
    listener: &TcpListener,
    token: &str,
    mut orders: UnboundedReceiver<Order>,
    tell: impl Fn(Vec<u8>) + Send + 'static,
) {
    let Ok((reader, mut writer)) = accept(listener, token).await.map(TcpStream::into_split) else {
        return;
    };
    let tell = Arc::new(Mutex::new(tell));
    let (reply, mut replies) = unbounded_channel();
    let (events, mut arrivals) = channel(MOST_PARTS);
    let services = Services::new(program, reply, events, Arc::clone(&tell));
    let writing = async {
        loop {
            let message = select! {
                biased;
                Some(message) = replies.recv() => message,
                order = orders.recv() => match order {
                    Some(Order::Tell(message)) => {
                        services.notice(&message);
                        message
                    }
                    Some(Order::Select { question, path, is_folder }) => {
                        services.select(question, path, is_folder);
                        continue;
                    }
                    None => break,
                },
                Some(message) = arrivals.recv() => message,
            };
            if send(&mut writer, &message).await.is_err() {
                break;
            }
        }
        let _ = writer.shutdown().await;
        sleep(EXIT).await;
    };
    let reading = async {
        let mut reader = BufReader::new(reader);
        while let Ok(Some(body)) = receive(&mut reader).await {
            let is_for_window = match decode(&body) {
                Ok(FromPlugin::Call { request, call }) => services.run(request, call),
                Ok(_) => true,
                Err(_) => break,
            };
            if is_for_window {
                tell.lock().unwrap_or_else(PoisonError::into_inner)(body);
            }
        }
    };
    select! {
        () = writing => {}
        () = reading => {}
    }
}

/// Waits for the connection of the plugin. Another program on this computer does not know the token.
async fn accept(listener: &TcpListener, token: &str) -> io::Result<TcpStream> {
    loop {
        let (mut stream, _) = listener.accept().await?;
        let mut sent = vec![0; token.len()];
        let read = timeout(REST, stream.read_exact(&mut sent)).await;
        if matches!(read, Ok(Ok(_))) && sent == token.as_bytes() {
            stream.set_nodelay(true)?;
            return Ok(stream);
        }
    }
}

struct State {
    wasi: WasiCtx,
    table: ResourceTable,
    limits: StoreLimits,
}

impl State {
    fn new(program: &Program, editor: SocketAddr, token: &str, errors: &Errors) -> Self {
        let reach = program.reach();
        // To accept connections from strangers is another decision for the user than to connect to a
        // server. With one right for both, each plugin with `network` could listen after an update.
        let is_allowed = move |address: SocketAddr, used| match used {
            // Each connection that the plugin opens has a new local port.
            SocketAddrUse::TcpBind => address.port() == 0 || reach.can_listen(address.port()),
            SocketAddrUse::TcpListen => reach.can_listen(address.port()),
            SocketAddrUse::TcpAccept => reach.accepts(address.ip()),
            SocketAddrUse::TcpConnect => address == editor || reach.has(address.ip()),
            SocketAddrUse::UdpBind => reach.has_udp() && reach.can_listen(address.port()),
            SocketAddrUse::UdpSend => reach.has_udp() && reach.has(address.ip()),
            SocketAddrUse::UdpReceive => reach.has_udp() && reach.accepts(address.ip()),
        };
        let wasi = WasiCtx::builder()
            .args(&[&program.id, &editor.to_string(), token])
            .stderr(errors.clone())
            // The check below decides about each address.
            .allow_tcp(true)
            .allow_udp(reach.has_udp())
            .allow_ip_name_lookup(reach.network || reach.local)
            .socket_addr_check(move |address, used| {
                let is_allowed = is_allowed(address, used);
                Box::pin(async move { is_allowed })
            })
            .build();
        let limits = StoreLimitsBuilder::new().memory_size(MEMORY).build();
        Self { wasi, table: ResourceTable::new(), limits }
    }
}

impl WasiView for State {
    fn ctx(&mut self) -> WasiCtxView<'_> {
        WasiCtxView { ctx: &mut self.wasi, table: &mut self.table }
    }
}

/// The end of the error output of a plugin.
#[derive(Clone, Default)]
struct Errors(Arc<Mutex<Vec<u8>>>);

impl Errors {
    /// Returns the last line with a reason. After a panic, a hint for developers follows it.
    fn last_line(&self) -> Option<String> {
        let text = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let text = String::from_utf8_lossy(&text);
        let mut lines = text.lines().map(str::trim).rev();
        let line = lines.find(|line| !line.is_empty() && !line.starts_with("note: "))?;
        Some(text_editor_interface::text::plain_name(line))
    }
}

impl IsTerminal for Errors {
    fn is_terminal(&self) -> bool {
        false
    }
}

impl StdoutStream for Errors {
    fn async_stream(&self) -> Box<dyn AsyncWrite + Send + Sync> {
        Box::new(self.clone())
    }
}

impl AsyncWrite for Errors {
    fn poll_write(
        self: Pin<&mut Self>,
        _: &mut Context<'_>,
        new: &[u8],
    ) -> Poll<io::Result<usize>> {
        let mut text = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        text.extend_from_slice(new);
        let old = text.len().saturating_sub(ERRORS);
        text.drain(..old);
        Poll::Ready(Ok(new.len()))
    }

    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_line_of_a_panic_is_its_reason() {
        let errors = Errors::default();
        assert_eq!(errors.last_line(), None);
        let text =
            "thread 'main' panicked at src/lib.rs:1:1:\nno\u{1b} key\nnote: run with `A=1`\n";
        errors.0.lock().unwrap().extend_from_slice(text.as_bytes());
        assert_eq!(errors.last_line().as_deref(), Some("no\u{fffd} key"));
    }
}
