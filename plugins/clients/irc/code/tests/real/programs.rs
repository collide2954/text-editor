use std::io::Write;
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use tempfile::TempDir;

/// A server that ends with the test.
pub struct Program {
    pub port: u16,
    child: Child,
    folder: TempDir,
}

impl Drop for Program {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Returns a port that no program uses at present.
fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

impl Program {
    fn start(port: u16, folder: TempDir, command: &mut Command) -> Self {
        let output = std::fs::File::create(folder.path().join("output")).unwrap();
        command.current_dir(folder.path()).stdin(Stdio::null()).stderr(output.try_clone().unwrap());
        let child = command.stdout(output).spawn().unwrap();
        let mut program = Self { port, child, folder };
        // ZNC waits for 30 seconds if it runs as root.
        for _ in 0..800 {
            if TcpStream::connect(("127.0.0.1", port)).is_ok() {
                return program;
            }
            assert_eq!(program.child.try_wait().unwrap(), None, "{}", program.output());
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("the server does not listen: {}", program.output());
    }

    fn output(&self) -> String {
        std::fs::read_to_string(self.folder.path().join("output")).unwrap()
    }
}

fn write(folder: &Path, name: &str, text: &str) {
    let file = folder.join(name);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(file, text).unwrap();
}

/// A simple server without capabilities, except for a few old ones.
pub fn ngircd() -> Program {
    let (port, folder) = (free_port(), tempfile::tempdir().unwrap());
    let config = format!(
        "[Global]\nName = irc.test.example\nInfo = Test\nPorts = {port}\nListen = 127.0.0.1\n\
         ServerUID = {user}\nServerGID = {group}\n[Limits]\nMaxPenaltyTime = 0\n\
         MaxConnectionsIP = 0\n[Options]\nIdent = no\nDNS = no\nPAM = no\n",
        user = id("-u"),
        group = id("-g"),
    );
    write(folder.path(), "ngircd.conf", &config);
    let mut command = Command::new("ngircd");
    command.args(["--nodaemon", "--config"]).arg(folder.path().join("ngircd.conf"));
    Program::start(port, folder, &mut command)
}

fn id(option: &str) -> String {
    let output = Command::new("id").arg(option).output().unwrap();
    String::from_utf8(output.stdout).unwrap().trim().into()
}

/// A server with most of the capabilities, and with accounts.
pub fn ergo() -> Program {
    let (port, folder) = (free_port(), tempfile::tempdir().unwrap());
    let config = include_str!("ergo.yaml").replace("PORT", &port.to_string());
    write(folder.path(), "ircd.yaml", &config);
    let file = folder.path().join("ircd.yaml");
    let mut init = Command::new("ergo");
    init.args(["initdb", "--quiet", "--conf"]).arg(&file).current_dir(folder.path());
    assert!(init.status().unwrap().success());
    let mut command = Command::new("ergo");
    command.args(["run", "--conf"]).arg(&file);
    Program::start(port, folder, &mut command)
}

/// The bouncer `soju` with the user `ada`, the password `cat` and a kind of store for messages. The
/// default differs between versions: `memory` has no `chathistory`, and `db` has it.
pub fn soju(store: &str) -> Program {
    let (port, folder) = (free_port(), tempfile::tempdir().unwrap());
    let database = folder.path().join("soju.db");
    let config = format!(
        "listen irc+insecure://127.0.0.1:{port}\ndb sqlite3 {}\nhostname soju.example\n\
         message-store {store}\n",
        database.display()
    );
    write(folder.path(), "config", &config);
    let file = folder.path().join("config");
    let mut create = Command::new("sojudb");
    create.arg("-config").arg(&file).args(["create-user", "ada"]).stdin(Stdio::piped());
    let mut child = create.spawn().unwrap();
    child.stdin.take().unwrap().write_all(b"cat\n").unwrap();
    assert!(child.wait().unwrap().success());
    let mut command = Command::new("soju");
    command.arg("-config").arg(&file);
    Program::start(port, folder, &mut command)
}

/// The bouncer ZNC with the user `ada`, the password `cat` and the network `test` at this port.
pub fn znc(server: u16) -> Program {
    let (port, folder) = (free_port(), tempfile::tempdir().unwrap());
    let config = format!(
        "Version = 1.9.0\n<Listener l>\n Port = {port}\n IPv4 = true\n IPv6 = false\n SSL = false\n\
         Host = 127.0.0.1\n</Listener>\n<User ada>\n Admin = true\n Nick = ada\n AltNick = ada_\n\
         Ident = ada\n RealName = Ada\n AutoClearChanBuffer = false\n AutoClearQueryBuffer = false\n\
         <Network test>\n Server = 127.0.0.1 {server}\n FloodRate = 9.00\n <Chan #rust>\n </Chan>\n\
         </Network>\n <Pass password>\n Method = SHA256\n Hash = {HASH}\n Salt = {SALT}\n </Pass>\n\
         </User>\n"
    );
    write(folder.path(), "configs/znc.conf", &config);
    let mut command = Command::new("znc");
    command.args(["--foreground", "--allow-root", "--datadir"]).arg(folder.path());
    Program::start(port, folder, &mut command)
}

const SALT: &str = "0123456789abcdefghij";
/// The digest of the password and the salt.
const HASH: &str = "8aa6aaec8a1195a6be45d87f79dc4f643b3d0b77c4de6f64d375d7e7cb286739";
