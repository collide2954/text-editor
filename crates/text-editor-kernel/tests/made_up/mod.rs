//! A kernel that knows a few words. It speaks the protocol with its own code, so that a mistake
//! of the client does not hide here too.

#![expect(clippy::unwrap_used, reason = "a kernel that panics says why, and its test fails")]

use std::time::Duration;
use std::{env, fs, process};

use hmac::{Hmac, Mac};
use serde_json::{Value, json};
use sha2::Sha256;
use zeromq::{PubSocket, RouterSocket, Socket, SocketRecv, SocketSend, ZmqMessage};

struct Kernel {
    key: String,
    mode: String,
    shell_port: u64,
    shell: RouterSocket,
    control: RouterSocket,
    news: PubSocket,
    signals: Signals,
    count: usize,
}

/// Listens for the signal that interrupts, from the start of the kernel on.
struct Signals {
    #[cfg(unix)]
    signals: tokio::signal::unix::Signal,
}

impl Signals {
    fn new() -> Self {
        #[cfg(unix)]
        let kind = tokio::signal::unix::SignalKind::interrupt();
        Self {
            #[cfg(unix)]
            signals: tokio::signal::unix::signal(kind).unwrap(),
        }
    }

    #[cfg(unix)]
    async fn next(&mut self) {
        self.signals.recv().await;
    }

    #[cfg(not(unix))]
    async fn next(&mut self) {
        std::future::pending().await
    }
}

struct Request {
    address: Vec<u8>,
    header: Value,
    content: Value,
}

pub fn play() {
    // The last line is what the client tells.
    std::panic::set_hook(Box::new(|panic| eprintln!("{}", panic.to_string().replace('\n', " "))));
    let arguments: Vec<String> = env::args().collect();
    let [.., mode, file] = &arguments[..] else { return };
    if mode == "missing" {
        eprintln!("/usr/bin/python3: No module named ipykernel_launcher");
        process::exit(1);
    }
    // The file is new only at the first start.
    if mode == "unlucky" && fs::File::create_new("started").is_ok() {
        eprintln!("zmq.error.ZMQError: Address already in use (addr='tcp://127.0.0.1:20001')");
        process::exit(1);
    }
    let Ok(file) = fs::read_to_string(file) else { return };
    let connection: Value = serde_json::from_str(&file).unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(async { Kernel::new(mode, &connection).await.live().await });
    process::exit(0);
}

async fn bind<S: Socket>(connection: &Value, channel: &str) -> S {
    let (ip, port) = (connection["ip"].as_str().unwrap(), &connection[channel]);
    let mut socket = S::new();
    socket.bind(&format!("tcp://{ip}:{port}")).await.unwrap();
    socket
}

impl Kernel {
    async fn new(mode: &str, connection: &Value) -> Self {
        assert_eq!(connection["signature_scheme"], "hmac-sha256");
        if mode == "shy" {
            // Something else has the port for a moment, and hangs up.
            let port = u16::try_from(connection["iopub_port"].as_u64().unwrap()).unwrap();
            let listener = std::net::TcpListener::bind(("127.0.0.1", port)).unwrap();
            let guests = [listener.accept().unwrap(), listener.accept().unwrap()];
            tokio::time::sleep(Duration::from_millis(100)).await;
            drop((guests, listener));
        }
        Self {
            key: connection["key"].as_str().unwrap().to_owned(),
            mode: mode.to_owned(),
            shell_port: connection["shell_port"].as_u64().unwrap(),
            // The channels do not open at once, as in a real kernel.
            shell: bind(connection, "shell_port").await,
            control: bind(connection, "control_port").await,
            news: bind(connection, "iopub_port").await,
            signals: Signals::new(),
            count: 0,
        }
    }

    async fn live(&mut self) {
        loop {
            tokio::select! {
                message = self.shell.recv() => {
                    let request = self.read(message.unwrap());
                    self.answer(&request).await;
                }
                message = self.control.recv() => {
                    let request = self.read(message.unwrap());
                    if self.control(&request).await {
                        return;
                    }
                }
                () = self.signals.next() => {}
            }
        }
    }

    fn sign(&self, parts: &[Vec<u8>]) -> String {
        let mut signature = Hmac::<Sha256>::new_from_slice(self.key.as_bytes()).unwrap();
        signature.update(&parts.concat());
        format!("{:x}", signature.finalize().into_bytes())
    }

    fn read(&self, message: ZmqMessage) -> Request {
        let frames: Vec<Vec<u8>> = message.into_vec().iter().map(|frame| frame.to_vec()).collect();
        let [address, start, signature, parts @ ..] = &frames[..] else { panic!() };
        assert_eq!((start.as_slice(), parts.len()), (b"<IDS|MSG>".as_slice(), 4));
        assert_eq!(String::from_utf8_lossy(signature), self.sign(parts));
        let read = |part: usize| serde_json::from_slice(&parts[part]).unwrap();
        Request { address: address.clone(), header: read(0), content: read(3) }
    }

    fn message(&self, first: &[u8], kind: &str, request: &Request, content: &Value) -> ZmqMessage {
        let header = json!({"msg_id": "of-the-kernel", "msg_type": kind, "version": "5.3"});
        let parts = [&header, &request.header, &json!({}), content];
        let parts = parts.map(|part| part.to_string().into_bytes());
        let signature = self.sign(&parts).into_bytes();
        let mut message = ZmqMessage::from(first.to_vec());
        for frame in [b"<IDS|MSG>".to_vec(), signature].into_iter().chain(parts) {
            message.push_back(frame.into());
        }
        message
    }

    async fn tell(&mut self, kind: &str, request: &Request, content: Value) {
        let message = self.message(kind.as_bytes(), kind, request, &content);
        self.news.send(message).await.unwrap();
    }

    async fn state(&mut self, state: &str, request: &Request) {
        self.tell("status", request, json!({"execution_state": state})).await;
    }

    async fn print(&mut self, text: &str, request: &Request) {
        self.tell("stream", request, json!({"name": "stdout", "text": text})).await;
    }

    /// Answers a request on the control channel, and returns whether the kernel ends.
    async fn control(&mut self, request: &Request) -> bool {
        if request.header["msg_type"] == "shutdown_request" && self.mode != "stubborn" {
            let reply = self.message(&request.address, "shutdown_reply", request, &json!({}));
            self.control.send(reply).await.unwrap();
            return true;
        }
        false
    }

    async fn answer(&mut self, request: &Request) {
        self.state("busy", request).await;
        let (kind, reply) = if request.header["msg_type"] == "kernel_info_request" {
            let language = json!({"name": "python", "version": "3.99"});
            ("kernel_info_reply", json!({"status": "ok", "language_info": language}))
        } else {
            assert_eq!(request.header["msg_type"], "execute_request");
            assert_eq!(request.content["allow_stdin"], false);
            self.count += 1;
            let status = self.execute(request).await;
            ("execute_reply", json!({"status": status, "execution_count": self.count}))
        };
        let reply = self.message(&request.address, kind, request, &reply);
        self.shell.send(reply).await.unwrap();
        if self.mode != "forgetful" || kind == "kernel_info_reply" {
            self.state("idle", request).await;
        }
    }

    async fn execute(&mut self, request: &Request) -> &'static str {
        if self.mode == "forged" {
            let key = std::mem::replace(&mut self.key, "another-key".into());
            self.print("forged\n", request).await;
            self.key = key;
        }
        let code = request.content["code"].as_str().unwrap().to_owned();
        for line in code.lines() {
            let (word, rest) = line.split_once(' ').unwrap_or((line, ""));
            let value = match word {
                "print" => {
                    self.print(&format!("{rest}\n"), request).await;
                    continue;
                }
                "flood" => {
                    for number in 0..rest.parse().unwrap() {
                        self.print(&format!("line {number}\n"), request).await;
                        tokio::task::yield_now().await;
                    }
                    continue;
                }
                "sleep" => {
                    let time = Duration::from_millis(rest.parse().unwrap());
                    tokio::time::sleep(time).await;
                    continue;
                }
                "fail" => return self.fail(rest, request).await,
                "forever" => {
                    self.wait_for_interrupt().await;
                    return self.fail("KeyboardInterrupt", request).await;
                }
                "die" => {
                    // The text needs a moment to leave.
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    eprintln!("Traceback\nOutOfLuck: the kernel dies\n");
                    process::exit(1);
                }
                "value" => rest.to_owned(),
                "count" => self.count.to_string(),
                "port" => self.shell_port.to_string(),
                "folder" => env::current_dir().unwrap().display().to_string(),
                "variable" => env::var(rest).unwrap(),
                other => panic!("{other}"),
            };
            let data = json!({"text/plain": value});
            self.tell("execute_result", request, json!({"data": data, "metadata": {}})).await;
        }
        "ok"
    }

    async fn fail(&mut self, name: &str, request: &Request) -> &'static str {
        let content = json!({"ename": name, "evalue": "", "traceback": [name]});
        self.tell("error", request, content).await;
        "error"
    }

    async fn wait_for_interrupt(&mut self) {
        tokio::select! {
            () = self.signals.next() => {}
            message = self.control.recv() => {
                assert_eq!(self.read(message.unwrap()).header["msg_type"], "interrupt_request");
            }
        }
    }
}
