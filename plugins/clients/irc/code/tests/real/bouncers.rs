use std::time::Duration;

use wasm_plugin_irc::Settings;

use crate::host::{Host, Peer};
use crate::programs::{Program, ngircd, soju, znc};

fn settings(port: u16, login: &str) -> Settings {
    Settings {
        port: Some(port),
        tls: false,
        login: Some(login.into()),
        ..Settings::new("Bouncer", "127.0.0.1", "ada")
    }
}

/// Connects to `soju` and adds a network to it.
fn with_network(bouncer: u16, server: u16) -> Host {
    let mut host = Host::new(settings(bouncer, "ada"), Some("cat"));
    host.until("online", Host::is_online);
    let command = format!("network create -name test -addr irc+insecure://127.0.0.1:{server}");
    host.say("", &format!("/msg BouncerServ {command}"));
    host.until("a network", |host| host.client.networks().len() == 2 && host.is_online());
    host
}

fn is_in(channel: &str) -> impl Fn(&Host) -> bool {
    move |host| host.find(channel).is_some_and(|chat| chat.is_joined)
}

#[test]
#[ignore = "it needs ngircd and soju"]
fn soju_shares_the_messages_and_the_read_position_between_clients() {
    let (server, bouncer) = (ngircd(), soju("db"));
    let mut host = with_network(bouncer.port, server.port);
    host.say_in("test", "/join #rust");
    host.until("in the channel", is_in("#rust"));
    let mut ben = Peer::new(server.port, "ben");
    ben.join("#rust");
    host.say("#rust", "hello");
    ben.wait("hello");
    ben.send("PRIVMSG #rust :hi ada");
    ben.send("PRIVMSG ada :a private word");
    host.until("two messages", |host| host.said("#rust").len() == 2 && host.find("ben").is_some());
    host.see_all("BouncerServ");
    assert_eq!(host.said("#rust"), ["ada: hello", "ben: hi ada"]);
    assert_eq!(host.client.news(), 2);
    host.see_all("#rust");
    host.wait(Duration::from_millis(500));

    // Another computer of the user.
    let mut other = Host::new(settings(bouncer.port, "ada"), Some("cat"));
    other.until("the same", |host| host.said("#rust").len() == 2 && host.said("ben").len() == 1);
    assert_eq!(other.chat("#rust").history.unread(), 0, "read by the first client");
    assert_eq!(other.client.news(), 1);
    other.say("ben", "from the other computer");
    host.until("the answer", |host| host.said("ben").len() == 2);
    other.see_all("ben");
    host.until("nothing new", |host| host.client.news() == 0);
}

#[test]
#[ignore = "it needs ngircd and soju"]
fn soju_with_a_database_has_no_doubled_and_no_missing_messages() {
    lose_the_connection_to(&soju("db"));
}

#[test]
#[ignore = "it needs ngircd and soju"]
fn soju_without_a_database_has_no_doubled_and_no_missing_messages() {
    lose_the_connection_to(&soju("memory"));
}

fn lose_the_connection_to(bouncer: &Program) {
    let server = ngircd();
    let mut host = with_network(bouncer.port, server.port);
    host.say_in("test", "/join #rust");
    host.until("in the channel", is_in("#rust"));
    let mut ben = Peer::new(server.port, "ben");
    ben.join("#rust");
    ben.send("PRIVMSG #rust :one");
    host.say("#rust", "two");
    ben.wait("two");
    host.until("two messages", |host| host.said("#rust").len() == 2);
    // Without a database, soju stores the position when the answer to its `PING` arrives.
    host.wait(Duration::from_millis(500));
    host.lose_connections_during(|| {
        ben.send("PRIVMSG #rust :three");
        ben.send("PRIVMSG cara :x");
        ben.wait(" 401 ");
    });
    host.until("three messages", |host| host.said("#rust").len() == 3);
    host.wait(Duration::from_secs(1));
    let mut said = host.said("#rust");
    assert_eq!(said.pop().unwrap(), "ben: three");
    said.sort();
    assert_eq!(said, ["ada: two", "ben: one"]);
}

#[test]
#[ignore = "it needs ngircd and soju"]
fn soju_shows_the_user_as_away_without_a_window() {
    let (server, bouncer) = (ngircd(), soju("db"));
    let mut host = with_network(bouncer.port, server.port);
    let mut ben = Peer::new(server.port, "ben");
    host.watch(false);
    let is_away = |ben: &mut Peer| {
        ben.send("WHOIS ada");
        ben.lines_until(" 318 ").iter().any(|line| line.contains(" 301 "))
    };
    let mut has = |expected: bool, host: &mut Host| {
        (0..50).any(|_| {
            host.wait(Duration::from_millis(100));
            is_away(&mut ben) == expected
        })
    };
    assert!(has(true, &mut host));
    host.watch(true);
    assert!(has(false, &mut host));
}

#[test]
#[ignore = "it needs ngircd and znc"]
fn znc_has_no_doubled_and_no_missing_messages() {
    let server = ngircd();
    let bouncer = znc(server.port);
    let mut ben = Peer::new(server.port, "ben");
    ben.join("#rust");
    let mut host = Host::new(settings(bouncer.port, "ada/test"), Some("cat"));
    host.until("in the channel", is_in("#rust"));
    ben.send("PRIVMSG #rust :ok");
    ben.send("PRIVMSG #rust :ok");
    host.say("#rust", "hello");
    ben.wait("hello");
    host.until("three messages", |host| host.said("#rust").len() == 3);
    host.lose_connections_during(|| {
        ben.send("PRIVMSG #rust :missed");
        ben.send("PRIVMSG ada :a private word");
        ben.send("PRIVMSG cara :x");
        ben.wait(" 401 ");
    });
    host.until("four", |host| host.said("#rust").len() == 4 && host.find("ben").is_some());
    host.wait(Duration::from_secs(1));
    let mut said = host.said("#rust");
    assert_eq!(said.pop().unwrap(), "ben: missed");
    said.sort();
    assert_eq!(said, ["ada: hello", "ben: ok", "ben: ok"]);
    assert_eq!(host.said("ben"), ["ben: a private word"]);
}
