//! Tests of the connections that a plugin accepts, and of UDP.

use std::io::Write;
use std::net::{IpAddr, TcpStream, UdpSocket};

use text_editor_interface::address::is_near;
use text_editor_protocol::{Call, Problem};

use super::network::{other_address, started};
use super::{PLUGIN, Window, package};

const REFUSED: &str = "PermissionDenied";

/// Returns the port of a command that opens a socket.
fn port(window: &Window, command: &str) -> u16 {
    window.ask(command).strip_prefix("port ").unwrap().parse().unwrap()
}

/// Connects to the plugin, and returns what it has heard.
fn call(window: &Window, address: IpAddr, port: u16) -> String {
    // Without a right, the connection ends at once.
    if let Ok(mut stream) = TcpStream::connect((address, port)) {
        let _ = stream.write_all(b"hello");
    }
    window.ask("accept")
}

#[test]
fn a_plugin_without_the_right_does_not_listen() {
    for rights in [&[][..], &["network"], &["network", "local", "downloads"]] {
        let data = tempfile::tempdir().unwrap();
        let window = started(data.path(), rights, &[]);
        for command in ["listen 0.0.0.0:0", "listen 127.0.0.1:0", "listen 0.0.0.0:51413"] {
            assert_eq!(window.ask(command), REFUSED, "{command} {rights:?}");
        }
        window.stop();
    }
}

#[test]
fn an_update_does_not_get_the_right_to_listen() {
    let data = tempfile::tempdir().unwrap();
    let lines = |rights: &str| format!("rights = [{rights}]");
    started(data.path(), &["network"], &[]).stop();
    let window = Window::open(data.path(), &package("1.0.1", &lines("'network'")));
    window.start();
    window.say();
    assert_eq!(window.ask("listen 0.0.0.0:0"), REFUSED);
    window.stop();

    let window = Window::open(data.path(), &package("1.0.2", &lines("'network', 'incoming'")));
    window.start();
    let (plugin, name) = (PLUGIN.to_owned(), "Fixture".to_owned());
    let rights = vec!["incoming".to_owned()];
    let missing = Problem::RightsMissing { plugin: plugin.clone(), name, rights: rights.clone() };
    assert_eq!(window.next(), Err(missing));
    window.call(Call::AllowRights { plugin, rights });
    window.start();
    window.say();
    port(&window, "listen 0.0.0.0:0");
    window.stop();
}

#[test]
fn a_plugin_with_the_right_accepts_other_computers() {
    let own = "127.0.0.1".parse().unwrap();
    for rights in [&["incoming"][..], &["incoming", "local"]] {
        let data = tempfile::tempdir().unwrap();
        let window = started(data.path(), rights, &[]);
        for low in [1, 80, 1023] {
            assert_eq!(window.ask(&format!("listen 0.0.0.0:{low}")), REFUSED);
        }
        let port = port(&window, "listen 0.0.0.0:0");
        let heard = call(&window, own, port);
        assert_eq!(heard, if rights.len() > 1 { "heard hello" } else { "no connection" });
        if let Some(other) = other_address() {
            assert_eq!(call(&window, other, port), "heard hello", "{rights:?}");
        }
        // The right is not one for connections that the plugin opens.
        assert_eq!(window.ask("connect 192.0.2.1:9"), REFUSED);
        window.stop();
    }
}

#[test]
fn messages_without_a_connection_need_two_rights() {
    for rights in [&["network"][..], &["incoming"], &["local"], &["network", "local"]] {
        let data = tempfile::tempdir().unwrap();
        let window = started(data.path(), rights, &[]);
        assert_eq!(window.ask("bind 0.0.0.0:0"), REFUSED, "{rights:?}");
        window.stop();
    }
    let probe = UdpSocket::bind("0.0.0.0:0").unwrap();
    let there = probe.local_addr().unwrap().port();
    let refused = "Err(PermissionDenied)";
    for rights in [&["network", "incoming"][..], &["network", "incoming", "local"]] {
        let data = tempfile::tempdir().unwrap();
        let window = started(data.path(), rights, &[]);
        let is_local = rights.contains(&"local");
        assert_eq!(window.ask("bind 0.0.0.0:53"), REFUSED);
        let port = port(&window, "bind 0.0.0.0:0");
        let tell = |address: &str| window.ask(&format!("tell {address}:{there}"));
        for address in ["127.0.0.1", "localhost"] {
            assert_eq!(tell(address), if is_local { "Ok(5)" } else { refused }, "{address}");
        }
        for address in ["192.168.255.254", "169.254.1.1", "239.255.255.250"] {
            assert!(is_local || tell(address) == refused, "{address}");
        }
        probe.send_to(b"one", ("127.0.0.1", port)).unwrap();
        assert_eq!(window.ask("hear"), if is_local { "heard one" } else { "no message" });
        if let Some(other) = other_address() {
            probe.send_to(b"two", (other, port)).unwrap();
            assert_eq!(window.ask("hear"), "heard two", "{rights:?}");
            let is_allowed = is_local || !is_near(other);
            assert_eq!(tell(&other.to_string()), if is_allowed { "Ok(5)" } else { refused });
        }
        window.stop();
    }
}
