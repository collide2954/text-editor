use std::net::Ipv4Addr;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::net::TcpStream;
use tokio::time::{sleep, timeout};
use uuid::Uuid;
use zeromq::{DealerSocket, Socket, SubSocket, ZmqResult};

const HOST: Ipv4Addr = Ipv4Addr::LOCALHOST;
/// The start of the line in which `start.py` prints the ports.
const LINE: &str = "kernel ";

/// The channels between the client and its kernel.
pub struct Sockets {
    pub shell: DealerSocket,
    pub control: DealerSocket,
    /// The channel for outputs, which Jupyter calls `iopub`.
    pub news: SubSocket,
}

/// The ports of the channels in the same order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ports([u16; 3]);

impl Ports {
    /// Finds the ports in the output of a kernel. A line without its end can be incomplete.
    pub fn find(output: &str) -> Option<Self> {
        let (lines, _) = output.rsplit_once('\n')?;
        let mut ports = lines.lines().filter_map(|line| {
            let ports = line.strip_prefix(LINE)?.split_whitespace().map(str::parse);
            ports.collect::<Result<Vec<u16>, _>>().ok()?.try_into().ok()
        });
        ports.next().map(Self)
    }

    /// Connects to the ports as soon as the kernel has opened them.
    pub async fn connect(self) -> ZmqResult<Sockets> {
        let [shell, control, news] = self.0;
        let mut news: SubSocket = connect(news).await;
        news.subscribe("").await?;
        Ok(Sockets { shell: connect(shell).await, control: connect(control).await, news })
    }
}

/// Returns a new key, and the data with the key for `start.py`.
pub fn secret() -> (String, Value) {
    let key = Uuid::new_v4().to_string();
    let data = json!({
        "transport": "tcp",
        "ip": HOST.to_string(),
        "key": key,
        "signature_scheme": "hmac-sha256",
    });
    (key, data)
}

/// Connects to a port as soon as the kernel has opened it.
///
/// Another program can use the port for a short time before that, so this retries until it succeeds.
/// The caller cancels it if the kernel ends.
async fn connect<S: Socket>(port: u16) -> S {
    let address = format!("tcp://{HOST}:{port}");
    loop {
        // The sockets could also wait for the port, but the pauses between their attempts grow.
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ports_are_found_in_a_complete_line() {
        let all = "a warning\nkernel 1 2 3\n";
        let first = (0..all.len()).find(|&end| Ports::find(&all[..end]).is_some());
        assert_eq!(first, None);
        assert_eq!(Ports::find(all), Some(Ports([1, 2, 3])));
        assert_eq!(Ports::find("kernel 1 2 3\r\n"), Some(Ports([1, 2, 3])));
        for other in ["kernel 1 2\n", "kernel 1 2 3 4\n", "kernel 1 2 70000\n", "kernel panic\n"] {
            assert_eq!(Ports::find(other), None, "{other}");
        }
    }
}
