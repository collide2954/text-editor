use wasm_plugin_irc::{Input, Positions, Settings, State};

use crate::world::{World, settings, with_login};

#[test]
fn a_connection_starts_with_the_capabilities_and_the_nick() {
    let mut world = World::new(Settings { real_name: Some("Ada L".into()), ..settings() });
    assert_eq!(world.sent(), ["CAP LS 302", "NICK ada", "USER ada 0 * :Ada L"]);
    assert_eq!(world.state(), State::Connecting);
    world.server(":irc.example.org CAP * LS * :server-time unknown batch");
    assert_eq!(world.sent(), [""; 0], "the list continues");
    world.server(":irc.example.org CAP * LS :sasl=PLAIN,EXTERNAL echo-message");
    assert_eq!(world.sent(), ["CAP REQ :batch echo-message server-time"], "without a login");
    world.server(":irc.example.org CAP * ACK :batch echo-message server-time");
    assert_eq!(world.sent(), ["CAP END"]);
    world.server(":irc.example.org 001 ada :Welcome\n:irc.example.org 376 ada :End");
    assert_eq!(world.state(), State::Online);
    assert_eq!(world.rows(""), ["Welcome"]);
}

#[test]
fn a_server_without_capabilities_works_too() {
    let mut world = World::new(settings());
    world.server(
        ":irc.example.org 421 * CAP :Unknown command
         :irc.example.org 001 ada :Welcome
         :irc.example.org 422 ada :No message of the day",
    );
    assert_eq!(world.state(), State::Online);
}

#[test]
fn a_refused_request_is_repeated_for_each_capability() {
    let mut world = World::new(settings());
    world.sent();
    world.server(
        ":irc.example.org CAP * LS :batch server-time
         :irc.example.org CAP * NAK :batch server-time",
    );
    assert_eq!(
        world.sent(),
        ["CAP REQ :batch server-time", "CAP REQ batch", "CAP REQ server-time"]
    );
    world.server(":irc.example.org CAP * NAK :batch");
    assert_eq!(world.sent(), [""; 0]);
    world.server(":irc.example.org CAP * ACK :server-time");
    assert_eq!(world.sent(), ["CAP END"]);
}

#[test]
fn a_login_uses_sasl() {
    let mut world = World::new(with_login());
    assert_eq!(world.sent(), ["CAP LS 302", "NICK ada", "USER ada 0 * ada"]);
    world.server(":irc.example.org CAP * LS :sasl\n:irc.example.org CAP * ACK :sasl");
    assert_eq!(world.sent(), ["CAP REQ sasl", "AUTHENTICATE PLAIN"]);
    world.server("AUTHENTICATE +");
    assert_eq!(world.sent(), ["AUTHENTICATE AGFkYQBjYXQ="]);
    world.server(
        ":irc.example.org 900 ada ada!a@b ada :You are logged in
         :irc.example.org 903 ada :Successful",
    );
    assert_eq!(world.sent(), ["CAP END"]);
}

#[test]
fn a_long_password_is_sent_in_parts() {
    // The text has 600 bytes, or 800 in base64.
    let mut world = World::new(settings());
    let settings = Settings { login: Some("ada".into()), ..settings() };
    let password = text_editor_interface::Secret("x".repeat(595));
    let id = world.network();
    world.client.edit(id, settings, Some(password), world.now);
    world.run();
    world.server("CAP * LS :sasl\nCAP * ACK :sasl\nAUTHENTICATE +");
    let parts: Vec<_> = world.sent().into_iter().filter(|line| line.starts_with("AUTH")).collect();
    let lengths: Vec<_> = parts.iter().map(|part| part.len() - "AUTHENTICATE ".len()).collect();
    assert_eq!(lengths, [5, 400, 400, 1]);
    assert_eq!(parts[3], "AUTHENTICATE +");
}

#[test]
fn a_wrong_login_ends_without_another_attempt() {
    let mut world = World::new(with_login());
    world.server("CAP * LS :sasl\nCAP * ACK :sasl\nAUTHENTICATE +");
    world.server(":irc.example.org 904 * :SASL authentication failed");
    let reason = "The login does not work. SASL authentication failed";
    assert_eq!(world.state(), State::Failed(reason.into()));
    world.wait(3_600_000);
    assert_eq!(world.open.len(), 1);
    assert_eq!(world.rows(""), [reason]);
    let shown = format!("{:?} {:?}", world.client, world.outputs);
    assert!(!shown.contains("\"cat\"") && !shown.contains("AGFkYQBjYXQ="));
}

#[test]
fn a_server_without_a_login_by_password_is_told() {
    let mut world = World::new(with_login());
    world.server("CAP * LS :sasl=EXTERNAL\nCAP * ACK :sasl");
    assert!(matches!(world.state(), State::Failed(reason) if reason.contains("does not offer")));
}

#[test]
fn a_login_without_sasl_is_the_server_password() {
    let mut world = World::new(with_login());
    world.sent();
    world.server("CAP * LS :server-time\nCAP * ACK :server-time");
    assert_eq!(world.sent(), ["CAP REQ server-time", "PASS ada:cat", "CAP END"]);
    assert!(world.rows("")[0].starts_with("The server does not support SASL."));
}

#[test]
fn a_password_without_a_login_is_that_of_the_server() {
    let mut world = World::new(Settings { has_password: true, ..settings() });
    assert_eq!(world.sent(), ["CAP LS 302", "PASS cat", "NICK ada", "USER ada 0 * ada"]);
    world.server(":irc.example.org 464 ada :Password incorrect");
    assert_eq!(world.state(), State::Failed("Password incorrect".into()));
}

#[test]
fn a_keyring_without_the_password_is_told() {
    let mut world = World::with(Vec::new(), Positions::new());
    let id = world.client.add(with_login(), None, world.now);
    while world.client.output().is_some() {}
    world.client.handle(Input::Password("ada@irc.example.org".into(), Ok(None)), world.now);
    let state = world.client.network(id).unwrap().state();
    assert!(matches!(state, State::Failed(reason) if reason.contains("not in the keyring")));
}

#[test]
fn a_nick_that_is_taken_gets_an_ending_until_it_is_free() {
    let mut world = World::new(settings());
    world.sent();
    world.server(":irc.example.org 433 * ada :Nickname is already in use");
    assert_eq!(world.sent(), ["NICK ada_"]);
    world.server(":irc.example.org 433 * ada_ :Nickname is already in use");
    assert_eq!(world.sent(), ["NICK ada__"]);
    world.server(":irc.example.org 001 ada__ :Welcome\n:irc.example.org 422 ada__ :None");
    assert_eq!(world.client.networks()[0].nick(), "ada__");
    world.wait(30_000);
    assert_eq!(world.sent(), ["NICK ada"]);
    world.server(":irc.example.org 433 ada__ ada :Nickname is already in use");
    assert_eq!(world.rows(""), ["Welcome"], "the attempts are not shown");
    world.wait(30_000);
    world.server(":ada__!a@ada.example NICK ada");
    world.sent();
    assert_eq!(world.client.networks()[0].nick(), "ada");
    assert_eq!(world.rows(""), ["Welcome", "Your nick is ada"]);
    world.wait(50_000);
    assert_eq!(world.sent(), [""; 0]);
}

#[test]
fn a_server_that_accepts_no_nick_does_not_receive_endless_ones() {
    let mut world = World::new(settings());
    for _ in 0..10 {
        world.server("433 * ada :Nickname is already in use");
    }
    assert!(matches!(world.state(), State::Waiting { reason, .. } if reason.contains("taken")));
}

#[test]
fn new_capabilities_are_enabled_and_old_ones_removed_during_a_connection() {
    let mut world = World::online("batch");
    world.sent();
    world.server(":irc.example.org CAP ada NEW :echo-message sasl other");
    assert_eq!(world.sent(), ["CAP REQ echo-message"]);
    world.server(":irc.example.org CAP ada ACK :echo-message");
    world.join("#rust");
    world.say("#rust", "a");
    assert_eq!(world.rows("#rust"), [""; 0], "the server sends the message back");
    world.server(":ada!a@ada.example PRIVMSG #rust a\n:irc.example.org CAP ada DEL :echo-message");
    world.say("#rust", "b");
    assert_eq!(world.rows("#rust"), ["ada: a", "ada: b"]);
}
