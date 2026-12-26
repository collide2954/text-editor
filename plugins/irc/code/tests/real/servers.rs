use std::time::Duration;

use wasm_plugin_irc::{Change, Settings, State};

use crate::host::{Host, Peer};
use crate::programs::{ergo, ngircd};

fn settings(port: u16) -> Settings {
    Settings { port: Some(port), tls: false, ..Settings::new("Test", "127.0.0.1", "ada") }
}

/// Joins `#rust` with another person in it.
fn in_channel(port: u16) -> (Host, Peer) {
    let mut host = Host::new(settings(port), None);
    host.until("online", Host::is_online);
    host.say("", "/join #rust");
    host.until("in the channel", |host| host.find("#rust").is_some_and(|chat| chat.is_joined));
    let mut ben = Peer::new(port, "ben");
    ben.join("#rust");
    (host, ben)
}

#[test]
#[ignore = "it needs ngircd"]
fn people_talk_on_ngircd() {
    let server = ngircd();
    let (mut host, mut ben) = in_channel(server.port);
    ben.send("PRIVMSG #rust :hello \u{2}ada\u{2}");
    host.until("a mention", |host| host.client.news() == 1);
    assert_eq!(host.said("#rust"), ["ben: hello ada"]);
    host.say("#rust", "/me waves");
    assert!(ben.wait("ACTION").contains("PRIVMSG #rust :\u{1}ACTION waves\u{1}"));
    let long = "\u{e9}\u{e8} ".repeat(300);
    host.say("#rust", &long);
    // The last lines wait for the limit of the client.
    host.wait(Duration::from_secs(5));
    let mut received = String::new();
    while received.chars().count() < long.trim().replace(' ', "").chars().count() {
        let line = ben.wait("PRIVMSG #rust :");
        assert!(line.len() + 2 <= 512);
        received += &line.split_once(" :").unwrap().1.replace(' ', "");
    }
    assert_eq!(received, long.replace(' ', ""), "the server cuts nothing");

    ben.send("PRIVMSG ada :a private word");
    host.until("a conversation", |host| host.find("ben").is_some());
    host.say("#rust", "/topic About Rust");
    host.until("a topic", |host| host.chat("#rust").topic == "About Rust");
    host.say("#rust", "/whois ben");
    let is_shown = |host: &Host| {
        host.chat("#rust").history.messages().any(|message| message.text.starts_with("ben ~ben"))
    };
    host.until("an answer", is_shown);
    host.say("#rust", "/nick ada2");
    host.until("another nick", |host| host.client.networks()[0].nick() == "ada2");
    ben.send("PART #rust :bye");
    let is_gone = |host: &Host| host.chat("#rust").members().count() == 1;
    host.until("alone", is_gone);
}

#[test]
#[ignore = "it needs ngircd"]
fn a_taken_nick_and_a_lost_connection_on_ngircd() {
    let server = ngircd();
    let ada = Peer::new(server.port, "ada");
    let mut host = Host::new(settings(server.port), None);
    host.until("online", Host::is_online);
    assert_eq!(host.client.networks()[0].nick(), "ada_");
    host.say("", "/join #rust");
    host.until("in the channel", |host| host.find("#rust").is_some_and(|chat| chat.is_joined));
    drop(ada);
    host.lose_connections();
    host.until("in the channel again", |host| host.chat("#rust").is_joined);
    drop(server);
    host.until("offline", |host| {
        matches!(host.client.networks()[0].state(), State::Waiting { .. })
    });
}

#[test]
#[ignore = "it needs ergo"]
fn the_history_of_ergo_is_complete_after_a_lost_connection() {
    let server = ergo();
    let (mut host, mut ben) = in_channel(server.port);
    ben.send("CAP REQ :echo-message");
    for number in 0..5 {
        ben.send(&format!("PRIVMSG #rust :{number}"));
    }
    host.say("#rust", "mine");
    host.until("six messages", |host| host.said("#rust").len() == 6);
    assert!(host.changes.iter().any(|change| matches!(change, Change::Sent(_))));
    host.see_all("#rust");
    host.lose_connections_during(|| {
        ben.send("PRIVMSG #rust :missed");
        ben.wait("missed");
    });
    host.until("the missed one", |host| host.said("#rust").len() == 7);
    host.wait(Duration::from_secs(1));
    let expected = ["ben: 0", "ben: 1", "ben: 2", "ben: 3", "ben: 4", "ada: mine", "ben: missed"];
    let mut said = host.said("#rust");
    said.sort_by_key(|row| expected.iter().position(|own| own == row));
    assert_eq!(said, expected);
    assert_eq!(host.chat("#rust").history.unread(), 1);
}

#[test]
#[ignore = "it needs ergo"]
fn a_new_client_loads_old_messages_of_ergo_in_pages() {
    let server = ergo();
    let mut ben = Peer::new(server.port, "ben");
    ben.join("#rust");
    ben.send("CAP REQ :echo-message");
    for number in 0..250 {
        ben.send(&format!("PRIVMSG #rust :{number}"));
        ben.wait(&format!(":{number}"));
        std::thread::sleep(Duration::from_millis(2));
    }
    let mut host = Host::new(settings(server.port), None);
    host.until("online", Host::is_online);
    host.say("", "/join #rust");
    // Ergo also counts the joins, which the client does not show in the history.
    host.until("the first page", |host| host.said("#rust").len() >= 95);
    assert_eq!(host.chat("#rust").history.unread(), 0);
    let mut pages = 0;
    while host.load_older("#rust") {
        host.until("another page", |host| !host.chat("#rust").is_loading());
        pages += 1;
    }
    assert!((2..=3).contains(&pages));
    let expected: Vec<_> = (0..250).map(|number| format!("ben: {number}")).collect();
    assert_eq!(host.said("#rust"), expected);
}

#[test]
#[ignore = "it needs ergo"]
fn an_account_of_ergo_is_used_and_a_wrong_password_is_told() {
    let server = ergo();
    let mut other = Peer::new(server.port, "ada");
    other.send("PRIVMSG NickServ :register cat-and-dog");
    other.wait("ccount created");
    drop(other);
    let settings = Settings { login: Some("ada".into()), ..settings(server.port) };
    let mut host = Host::new(settings.clone(), Some("cat-and-dog"));
    host.until("online", Host::is_online);
    host.say("", "/whois ada");
    let has_account = |host: &Host| {
        host.chat("").history.messages().any(|message| message.text.contains("logged in"))
    };
    host.until("an account", has_account);
    let mut host = Host::new(settings, Some("wrong"));
    let has_failed = |host: &Host| matches!(host.client.networks()[0].state(), State::Failed(_));
    host.until("refused", has_failed);
}
