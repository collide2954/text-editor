//! A kernel that knows a few words. It speaks the protocol with its own code, so that a mistake
//! of the client does not hide here too.

use std::net::TcpListener;
use std::time::Duration;
use std::{env, process};

use hmac::{Hmac, Mac};
use serde_json::{Value, json};
use sha2::Sha256;
use tokio::time::timeout;
use zeromq::{Endpoint, PubSocket, RouterSocket, Socket, SocketRecv, SocketSend, ZmqMessage};

struct Kernel {
    key: String,
    mode: String,
    shell_port: u16,
    shell: RouterSocket,
    control: RouterSocket,
    news: PubSocket,
    count: usize,
    /// The value of the only variable.
    limit: String,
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
    let [.., mode] = &arguments[..] else { return };
    let Ok(connection) = env::var("TEXT_EDITOR_KERNEL") else { return };
    if mode == "missing" {
        eprintln!("/usr/bin/python3: No module named ipykernel_launcher");
        process::exit(1);
    }
    let connection: Value = serde_json::from_str(&connection).unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(async { Kernel::new(mode, &connection).await.live().await });
    process::exit(0);
}

/// Opens a channel at a free port.
async fn bind<S: Socket>() -> (S, u16) {
    let mut socket = S::new();
    match socket.bind("tcp://127.0.0.1:0").await.unwrap() {
        Endpoint::Tcp(_, port) => (socket, port),
        other => panic!("{other}"),
    }
}

impl Kernel {
    async fn new(mode: &str, connection: &Value) -> Self {
        assert_eq!(connection["signature_scheme"], "hmac-sha256");
        assert_eq!(
            (&connection["ip"], &connection["transport"]),
            (&json!("127.0.0.1"), &json!("tcp"))
        );
        let (shell, shell_port) = bind().await;
        let (control, control_port) = bind().await;
        // The name of the test is before this in the same line.
        let tell = |port| println!("\nkernel {shell_port} {control_port} {port}");
        let news = if mode == "shy" {
            // Something else has the port for a moment, and hangs up.
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            tell(port);
            let guests = [listener.accept().unwrap(), listener.accept().unwrap()];
            tokio::time::sleep(Duration::from_millis(100)).await;
            drop((guests, listener));
            let mut news = PubSocket::new();
            news.bind(&format!("tcp://127.0.0.1:{port}")).await.unwrap();
            news
        } else {
            let (news, port) = bind().await;
            tell(port);
            news
        };
        Self {
            key: connection["key"].as_str().unwrap().to_owned(),
            mode: mode.to_owned(),
            shell_port,
            shell,
            control,
            news,
            count: 0,
            limit: String::new(),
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
        if self.mode == "slow" && request.header["msg_type"] == "execute_request" {
            // As in `ipykernel`, an interrupt before the start of the code is lost.
            let _ = timeout(Duration::from_millis(200), self.control.recv()).await;
        }
        self.state("busy", request).await;
        let (kind, reply) = if request.header["msg_type"] == "kernel_info_request" {
            let language = json!({"name": "python", "version": "3.99"});
            ("kernel_info_reply", json!({"status": "ok", "language_info": language}))
        } else {
            assert_eq!(request.header["msg_type"], "execute_request");
            assert_eq!(request.content["allow_stdin"], false);
            let expression = request.content["user_expressions"]["value"].as_str();
            if expression.is_none() {
                self.count += 1;
                let input = json!({"code": request.content["code"], "execution_count": self.count});
                self.tell("execute_input", request, input).await;
            }
            let status = self.execute(request).await;
            let values = json!({"value": expression.map(|expression| self.evaluate(expression))});
            let count = self.count;
            let reply = json!({
                "status": status,
                "ename": "Oops",
                "evalue": "from the reply",
                "execution_count": count,
                "user_expressions": values,
            });
            ("execute_reply", reply)
        };
        if self.mode != "mute" || kind == "kernel_info_reply" {
            let reply = self.message(&request.address, kind, request, &reply);
            self.shell.send(reply).await.unwrap();
        }
        if self.mode != "forgetful" || kind == "kernel_info_reply" {
            self.state("idle", request).await;
        }
    }

    /// Returns the value of an expression, which is a request of the editor.
    fn evaluate(&self, expression: &str) -> Value {
        if expression == "nothing" {
            return json!({"status": "error", "ename": "NameError", "evalue": expression});
        }
        let content = if expression.contains("'table',") {
            // The first rows, and the ones after them.
            let count = if expression.contains(",0,1000,") { 3 } else { 1 };
            let rows = vec![["1"]; count];
            json!({"heads": [["a"]], "rows": rows, "labels": 0, "count": 4, "note": ""})
        } else {
            let runs = json!(["runs", "int", "", self.count.to_string(), false]);
            json!({"variables": [["d", "DataFrame", "4 x 1", "a", true], runs], "others": 1})
        };
        let content = json!({"ok": content});
        json!({"status": "ok", "data": {"text/plain": "Answer", "application/json": content}})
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
                // Has as many lines as the parameter.
                "limit" if rest == "# rows" => vec!["row"; self.limit.parse().unwrap()].join("\n"),
                "limit" => match rest.strip_prefix("= ") {
                    Some(value) => {
                        value.clone_into(&mut self.limit);
                        continue;
                    }
                    None => format!("limit is {}", self.limit),
                },
                "page" => {
                    let data = json!({"text/html": rest});
                    let content = json!({"data": data, "metadata": {}});
                    self.tell("display_data", request, content).await;
                    continue;
                }
                "value" => rest.to_owned(),
                "count" => self.count.to_string(),
                "port" => self.shell_port.to_string(),
                "folder" => env::current_dir().unwrap().display().to_string(),
                other => panic!("{other}"),
            };
            let data = json!({"text/plain": value});
            self.tell("execute_result", request, json!({"data": data, "metadata": {}})).await;
        }
        "ok"
    }

    async fn fail(&mut self, name: &str, request: &Request) -> &'static str {
        if self.mode != "silent" {
            let content = json!({"ename": name, "evalue": "", "traceback": [name]});
            self.tell("error", request, content).await;
        }
        "error"
    }

    async fn wait_for_interrupt(&mut self) {
        let message = self.control.recv().await;
        assert_eq!(self.read(message.unwrap()).header["msg_type"], "interrupt_request");
    }
}
