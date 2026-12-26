//! Tests of the connections and the files of a plugin, with real servers on this computer.

use std::io::{ErrorKind, Read, Write};
use std::net::{IpAddr, Shutdown, TcpListener, TcpStream, UdpSocket};
use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::thread;
use std::time::{Duration, Instant};

use rcgen::{BasicConstraints, CertificateParams, IsCa, Issuer, KeyPair, date_time_ymd};
use rustls::crypto::aws_lc_rs;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::{ServerConfig, ServerConnection, StreamOwned};
use text_editor_interface::{MOST_CONNECTIONS, MOST_WAITING};
use text_editor_plugin::sha256;
use text_editor_protocol::Call;

use super::{PLUGIN, Window, package, wait_for_exit};

pub const DONE: &str = "Ok(Done)";
const ENDED: &str = "The connection is not open";
/// More data than the systems of both sides can store.
const ALL: usize = 256 * 1024 * 1024;

/// Starts the plugin with rights that the user has allowed.
pub fn started(data: &Path, rights: &[&str], variables: &[(&str, &Path)]) -> Window {
    let package = package("1.0.0", &format!("rights = {rights:?}"));
    let window = Window::with(data, crate::shared::bring(&package), variables);
    if !rights.is_empty() {
        let rights = rights.iter().map(|right| (*right).to_owned()).collect();
        window.call(Call::AllowRights { plugin: PLUGIN.into(), rights });
    }
    window.start();
    window.say();
    window
}

/// Runs a server for one connection after the other. Returns its port and what the connections did.
fn serve<T: Send + 'static>(
    mut each: impl FnMut(TcpStream) -> T + Send + 'static,
) -> (u16, Receiver<T>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (sender, results) = channel();
    thread::spawn(move || {
        for stream in listener.incoming() {
            if sender.send(each(stream.unwrap())).is_err() {
                return;
            }
        }
    });
    (port, results)
}

/// Repeats all data until the client closes the connection, and returns it.
fn echo(mut stream: impl Read + Write) -> String {
    let (mut all, mut part) = (Vec::new(), [0; 1024]);
    while let Ok(count @ 1..) = stream.read(&mut part) {
        all.extend_from_slice(&part[..count]);
        stream.write_all(&part[..count]).unwrap();
    }
    String::from_utf8(all).unwrap()
}

#[test]
fn a_plugin_transfers_data_until_one_side_ends() {
    let data = tempfile::tempdir().unwrap();
    let window = started(data.path(), &["local"], &[]);
    let (port, heard) = serve(echo);
    let dial = format!("dial 1 127.0.0.1 {port} plain");
    assert_eq!(window.ask("write 1 early"), ENDED);
    assert_eq!(window.ask(&dial), DONE);
    assert_eq!(window.ask(&dial), "The plugin already has this connection");
    let mut said = [window.ask("write 1 one"), window.say()];
    said.sort();
    assert_eq!(said, ["1 received one", DONE]);
    assert_eq!(window.ask("hang 1"), DONE);
    assert_eq!(heard.recv().unwrap(), "one");
    assert_eq!(window.ask("hang 1"), DONE, "it has already ended");
    assert_eq!(window.ask("write 1 late"), ENDED);

    let (port, _heard) = serve(|mut stream| stream.write_all(b"bye").unwrap());
    window.run(&format!("dial 1 localhost {port} plain"));
    assert_eq!([(); 3].map(|()| window.say()), [DONE, "1 received bye", "1 ended None"]);

    let closed = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let refused = window.ask(&format!("dial 1 127.0.0.1 {closed} plain"));
    assert_eq!(refused, "The server refused the connection");
    let missing = window.ask("dial 1 missing.invalid 1 plain");
    assert!(
        missing == "The server missing.invalid was not found" || missing.contains("NotAllowed")
    );
    window.stop();
}

/// The data that is already sent arrives, also when the server has sent something that the plugin has
/// not read.
#[test]
fn the_last_data_arrives() {
    let data = tempfile::tempdir().unwrap();
    let window = started(data.path(), &["local"], &[]);
    let (port, heard) = serve(|mut stream| {
        thread::sleep(Duration::from_millis(300));
        let (mut all, mut part) = (0, vec![0; 64 * 1024]);
        while let Ok(count @ 1..) = stream.read(&mut part) {
            all += count;
            stream.write_all(b"more").unwrap();
        }
        all
    });
    assert_eq!(window.ask(&format!("dial 1 127.0.0.1 {port} plain")), DONE);
    window.run("flood 16");
    window.run("hang 1");
    assert_eq!(heard.recv().unwrap(), 16 * 64 * 1024);
    // The answers of the server can arrive before the last command.
    let said = std::iter::repeat_with(|| window.say()).filter(|said| !said.contains("received"));
    assert_eq!(said.take(17).collect::<Vec<_>>(), vec![DONE; 17]);
    window.stop();
}

/// Returns an address of this computer that stands for another computer.
pub fn other_address() -> Option<IpAddr> {
    let probe = UdpSocket::bind("0.0.0.0:0").unwrap();
    let own = probe.connect("192.0.2.1:9").and_then(|()| probe.local_addr()).ok();
    own.map(|own| own.ip()).filter(|own| !own.is_loopback() && own.is_ipv4())
}

#[test]
fn each_address_needs_its_right() {
    let (port, _heard) = serve(echo);
    let own = other_address();
    let refused = "Err(NotAllowed)";
    for rights in [&[][..], &["network"], &["local"], &["network", "local"]] {
        let data = tempfile::tempdir().unwrap();
        let window = started(data.path(), rights, &[]);
        let has = |right| rights.contains(&right);
        for host in ["127.0.0.1", "localhost"] {
            let said = window.ask(&format!("dial 1 {host} {port} plain"));
            assert_eq!(said, if has("local") { DONE } else { refused }, "{host} {rights:?}");
            window.ask("hang 1");
        }
        if let Some(own) = own {
            let said = window.ask(&format!("dial 1 {own} {port} plain"));
            let refused_by_server = "The server refused the connection";
            assert_eq!(said, if has("network") { refused_by_server } else { refused });
        }
        window.stop();
    }
}

#[test]
fn a_plugin_has_a_maximum_number_of_connections() {
    let data = tempfile::tempdir().unwrap();
    let window = started(data.path(), &["local"], &[]);
    let mut open = Vec::new();
    let (port, _heard) = serve(move |stream| open.push(stream));
    let dial = |number: usize| window.ask(&format!("dial {number} 127.0.0.1 {port} plain"));
    for number in 0..MOST_CONNECTIONS {
        assert_eq!(dial(number), DONE);
    }
    assert_eq!(dial(MOST_CONNECTIONS), "The plugin has too many connections");
    assert_eq!(window.ask("hang 7"), DONE);
    assert_eq!(dial(MOST_CONNECTIONS), DONE);
    window.stop();
}

#[test]
fn a_slow_plugin_stops_the_server() {
    let data = tempfile::tempdir().unwrap();
    let window = started(data.path(), &["local"], &[]);
    let (port, sent) = serve(|mut stream| {
        let part = vec![b'a'; 1024 * 1024];
        // On Windows, a write with a timeout can send its data although it fails.
        stream.set_nonblocking(true).unwrap();
        let (mut sent, mut last) = (0, Instant::now());
        while sent < ALL && last.elapsed() < Duration::from_secs(1) {
            match stream.write(&part) {
                Ok(count) => (sent, last) = (sent + count, Instant::now()),
                Err(error) if error.kind() == ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(error) => panic!("{error}"),
            }
        }
        sent
    });
    assert_eq!(window.ask(&format!("dial 1 127.0.0.1 {port} plain")), DONE);
    window.run("sleep 4");
    let sent = sent.recv().unwrap();
    assert!(sent < ALL / 4, "{sent} bytes wait for the plugin");
    // The plugin repeats a part of up to 100 bytes, and the network can make such a part.
    let end = std::iter::repeat_with(|| window.say()).find(|said| !said.contains("received"));
    assert_eq!(end.as_deref(), Some("1 ended None"));
    assert_eq!(window.ask("total"), format!("{sent} bytes"), "nothing is lost");
    window.stop();
}

#[test]
fn a_slow_server_stops_the_plugin() {
    let data = tempfile::tempdir().unwrap();
    let window = started(data.path(), &["local"], &[]);
    let (go, wait) = channel::<()>();
    let (port, heard) = serve(move |mut stream| {
        wait.recv().unwrap();
        let mut all = Vec::new();
        stream.read_to_end(&mut all).unwrap();
        all.len()
    });
    assert_eq!(window.ask(&format!("dial 1 127.0.0.1 {port} plain")), DONE);
    let count = 1000;
    window.run(&format!("flood {count}"));
    let (mut sent, mut refused) = (0, 0);
    let mut hear = |said: String| match said.as_str() {
        DONE => sent += 1,
        "Too much data waits for the server" => refused += 1,
        other => panic!("{other}"),
    };
    // The calls that wait get their outcome only after the server reads.
    for _ in 0..count - MOST_WAITING / (64 * 1024) {
        hear(window.say());
    }
    go.send(()).unwrap();
    for _ in 0..MOST_WAITING / (64 * 1024) {
        hear(window.say());
    }
    assert!(refused > count / 2, "{refused}");
    assert_eq!(window.ask("hang 1"), DONE);
    assert_eq!(heard.recv().unwrap(), sent * 64 * 1024, "a refused call sends nothing");
    window.stop();
}

/// A certificate with its key.
struct Identity {
    certificate: CertificateDer<'static>,
    key: PrivateKeyDer<'static>,
}

impl Identity {
    fn new(name: &str, year: i32, issuer: Option<&Issuer<'_, KeyPair>>) -> Self {
        let mut wanted = CertificateParams::new(vec![name.to_owned()]).unwrap();
        wanted.not_after = date_time_ymd(year, 1, 1);
        let key = KeyPair::generate().unwrap();
        let certificate = match issuer {
            Some(issuer) => wanted.signed_by(&key, issuer),
            None => wanted.self_signed(&key),
        };
        let certificate = certificate.unwrap().der().clone();
        Self { certificate, key: PrivateKeyDer::try_from(key.serialize_der()).unwrap() }
    }

    /// A certificate that can issue others.
    fn of_issuer(name: &str) -> Self {
        let mut wanted = CertificateParams::new(vec![name.to_owned()]).unwrap();
        wanted.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        let key = KeyPair::generate().unwrap();
        let certificate = wanted.self_signed(&key).unwrap().der().clone();
        Self { certificate, key: PrivateKeyDer::try_from(key.serialize_der()).unwrap() }
    }

    /// Returns the SHA-256 in the form of the test plugin.
    fn hash(&self) -> String {
        format!("{:?}", sha256(&self.certificate))
    }

    /// Runs a server with this certificate that repeats all data.
    fn serve(self) -> u16 {
        let provider = Arc::new(aws_lc_rs::default_provider());
        let configuration = ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![self.certificate], self.key)
            .unwrap();
        let configuration = Arc::new(configuration);
        let (port, results) = serve(move |stream| {
            let connection = ServerConnection::new(Arc::clone(&configuration)).unwrap();
            echo(StreamOwned::new(connection, stream))
        });
        thread::spawn(move || results.iter().count());
        port
    }
}

/// Sends a word over an encrypted connection, and closes it.
fn talk(window: &Window) {
    let mut said = [window.ask("write 1 secret"), window.say()];
    said.sort();
    assert_eq!(said, ["1 received secret", DONE]);
    assert_eq!(window.ask("hang 1"), DONE);
}

const UNKNOWN: &str = " The system does not know the issuer of the certificate";

#[test]
fn a_certificate_that_the_system_does_not_trust_needs_its_fingerprint() {
    let data = tempfile::tempdir().unwrap();
    let window = started(data.path(), &["local"], &[]);
    // The name does not matter for a certificate that the user trusts.
    let own = Identity::new("bouncer.example", 2100, None);
    let hash = own.hash();
    let dial = format!("dial 1 127.0.0.1 {} tls", own.serve());
    let other = Identity::new("localhost", 2100, None).hash();
    for trusted in ["", &format!(" {other}")] {
        let said = window.ask(&format!("{dial}{trusted}"));
        let reason = said.strip_prefix(&hash).unwrap();
        assert_eq!(reason, UNKNOWN);
    }
    assert_eq!(window.ask(&format!("{dial} {hash}")), DONE);
    talk(&window);

    // `openssl` makes such a certificate if nobody issues it.
    let own = Identity::of_issuer("localhost");
    let hash = own.hash();
    let dial = format!("dial 1 localhost {} tls", own.serve());
    let said = window.ask(&dial);
    let reason = said.strip_prefix(&hash).unwrap();
    // Windows looks at the issuer first.
    let expected =
        if cfg!(windows) { UNKNOWN } else { " The certificate is not made for a server" };
    assert_eq!(reason, expected);
    assert_eq!(window.ask(&format!("{dial} {hash}")), DONE);
    talk(&window);

    let (port, _heard) = serve(|mut stream| {
        stream.write_all(b"NOTICE * :Looking up your host\r\n").unwrap();
        stream.shutdown(Shutdown::Write).unwrap();
        stream
    });
    let said = window.ask(&format!("dial 1 127.0.0.1 {port} tls"));
    assert_eq!(said, "The server does not use TLS on this port");
    window.stop();
}

/// On Windows, a test cannot add an authority without a change of the system.
#[cfg(unix)]
#[test]
fn a_certificate_of_a_trusted_authority_needs_the_right_name_and_time() {
    let mut authority = CertificateParams::new(Vec::new()).unwrap();
    authority.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let key = KeyPair::generate().unwrap();
    let certificate = authority.self_signed(&key).unwrap();
    let issuer = Issuer::new(authority, key);
    let (data, files) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let file = files.path().join("authority.pem");
    std::fs::write(&file, pem(certificate.der())).unwrap();

    let window = started(data.path(), &["local"], &[("SSL_CERT_FILE", &file)]);
    let dial = |name, year| {
        let port = Identity::new(name, year, Some(&issuer)).serve();
        window.ask(&format!("dial 1 localhost {port} tls"))
    };
    assert_eq!(dial("localhost", 2100), DONE);
    talk(&window);
    let other = dial("irc.example", 2100);
    assert!(other.ends_with("] The certificate is for another server"), "{other}");
    let old = dial("localhost", 2020);
    assert!(old.ends_with("] The certificate has expired"), "{old}");
    window.stop();
}

#[cfg(unix)]
fn pem(certificate: &[u8]) -> String {
    use base64::prelude::{BASE64_STANDARD, Engine as _};
    let text = BASE64_STANDARD.encode(certificate);
    let lines: Vec<_> = text.as_bytes().chunks(64).map(String::from_utf8_lossy).collect();
    format!("-----BEGIN CERTIFICATE-----\n{}\n-----END CERTIFICATE-----\n", lines.join("\n"))
}

#[test]
fn the_files_of_a_plugin_stay() {
    let data = tempfile::tempdir().unwrap();
    let window = started(data.path(), &[], &[]);
    assert_eq!(window.ask("load a.toml"), "Ok(Loaded(None))");
    assert_eq!(window.ask("save a.toml one"), DONE);
    assert_eq!(window.ask("save ../a.toml one"), "The plugin used a wrong file name");
    window.stop();
    wait_for_exit(data.path());
    let window = started(data.path(), &[], &[]);
    assert_eq!(window.ask("load a.toml"), "one");
    window.stop();
}
