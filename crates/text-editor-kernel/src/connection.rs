use std::io::{self, Write};
use std::net::{Ipv4Addr, TcpListener};
use std::ops::Range;
use std::path::Path;
use std::sync::LazyLock;
use std::sync::atomic::{AtomicU16, Ordering};
use std::time::Duration;

use serde_json::json;
use tempfile::TempPath;
use tokio::net::TcpStream;
use tokio::time::{sleep, timeout};
use uuid::Uuid;
use zeromq::{DealerSocket, Socket, SubSocket, ZmqResult};

use crate::message::Signer;

const HOST: Ipv4Addr = Ipv4Addr::LOCALHOST;
/// The ports to choose from.
///
/// Linux and Windows take the port of each connection from above these. A port from there can be
/// taken again before the kernel opens it.
const PORTS: Range<u16> = 20_000..32_000;

/// The ports and the key that a client shares with its kernel, in a file that only the user of the
/// computer can read.
pub struct Connection {
    file: TempPath,
    key: String,
    shell: u16,
    control: u16,
    news: u16,
}

/// The channels of a kernel that a client needs.
pub struct Sockets {
    pub shell: DealerSocket,
    pub control: DealerSocket,
    /// Brings the outputs. Jupyter calls it `iopub`.
    pub news: SubSocket,
}

impl Connection {
    pub fn new() -> io::Result<Self> {
        // All ports are open at the same time, so that no two are the same.
        let listeners = [free()?, free()?, free()?, free()?, free()?];
        let mut ports = [0; 5];
        for (port, listener) in ports.iter_mut().zip(&listeners) {
            *port = listener.local_addr()?.port();
        }
        let [shell, control, news, input, heartbeat] = ports;
        let key = Uuid::new_v4().to_string();
        let content = json!({
            "transport": "tcp",
            "ip": HOST.to_string(),
            "shell_port": shell,
            "control_port": control,
            "iopub_port": news,
            "stdin_port": input,
            "hb_port": heartbeat,
            "key": key,
            "signature_scheme": "hmac-sha256",
        });
        let mut file = tempfile::Builder::new().prefix("kernel-").suffix(".json").tempfile()?;
        file.write_all(content.to_string().as_bytes())?;
        Ok(Self { file: file.into_temp_path(), key, shell, control, news })
    }

    pub fn file(&self) -> &Path {
        &self.file
    }

    pub fn signer(&self) -> Signer {
        Signer::new(&self.key)
    }

    /// Waits until the kernel has opened its ports, and connects to them.
    pub async fn connect(&self) -> ZmqResult<Sockets> {
        let mut news: SubSocket = connect(self.news).await;
        news.subscribe("").await?;
        Ok(Sockets { shell: connect(self.shell).await, control: connect(self.control).await, news })
    }
}

/// Connects to a port as soon as the kernel has opened it.
///
/// Before that, something else can answer there for a moment. So this never gives up. It is of no
/// use any more when the kernel has ended, and its caller watches that.
async fn connect<S: Socket>(port: u16) -> S {
    let address = format!("tcp://{HOST}:{port}");
    loop {
        // The sockets can wait for the port too, but with longer and longer pauses.
        let probe = timeout(Duration::from_millis(200), TcpStream::connect((HOST, port))).await;
        if matches!(probe, Ok(Ok(_))) {
            let mut socket = S::new();
            if let Ok(Ok(())) = timeout(Duration::from_secs(5), socket.connect(&address)).await {
                return socket;
            }
        }
        sleep(Duration::from_millis(20)).await;
    }
}

/// Finds a free port, and holds it as long as the result lives.
///
/// The kernel opens its ports much later than this program has let go of them. So each kernel gets
/// other ports, also when many start at the same time.
fn free() -> io::Result<TcpListener> {
    static NEXT: LazyLock<AtomicU16> =
        LazyLock::new(|| AtomicU16::new(Uuid::new_v4().as_fields().1));
    for _ in PORTS {
        let next = NEXT.fetch_add(1, Ordering::Relaxed) % (PORTS.end - PORTS.start);
        if let Ok(listener) = TcpListener::bind((HOST, PORTS.start + next)) {
            return Ok(listener);
        }
    }
    TcpListener::bind((HOST, 0))
}
