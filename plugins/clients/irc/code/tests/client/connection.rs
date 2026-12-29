use text_editor_interface::Secret;
use wasm_plugin_irc::{Closed, Fingerprint, Input, Output, Positions, Settings, State};

use crate::world::{NOW, SECOND, World, settings, with_login};

const CERTIFICATE: Fingerprint = Fingerprint([7; 32]);

#[test]
fn a_lost_connection_is_opened_again_with_growing_delays() {
    let mut world = World::online("");
    world.lose();
    let State::Waiting { reason, until } = world.state() else { panic!() };
    assert_eq!((reason.as_str(), until), ("The connection was reset", NOW + 4 * SECOND));
    world.wait(3 * SECOND);
    assert_eq!(world.open.len(), 1);
    world.wait(SECOND);
    assert_eq!(world.open.len(), 2);
    world.lose();
    world.wait(7 * SECOND);
    assert_eq!(world.open.len(), 2);
    world.wait(SECOND);
    world.register("", "");
    world.wait(70 * SECOND);
    world.server("PONG 1");
    world.lose();
    assert!(
        matches!(world.state(), State::Waiting { until, .. } if until == world.now + 4 * SECOND)
    );
}

#[test]
fn a_failure_without_an_earlier_connection_has_its_own_time() {
    let mut world = World::new(settings());
    world.wait(5 * SECOND);
    world.lose();
    let last = world.chat("").history.messages().last().unwrap();
    assert_eq!((last.text.as_str(), last.time), ("The connection was reset", NOW + 5 * SECOND));
}

#[test]
fn a_new_window_does_not_wait_for_the_next_attempt() {
    let mut world = World::online("");
    world.client.handle(Input::Watched(false), world.now);
    world.lose();
    world.client.handle(Input::Watched(true), world.now);
    world.run();
    assert_eq!(world.open.len(), 2);
}

#[test]
fn a_silent_server_receives_a_ping_and_then_the_connection_ends() {
    let mut world = World::online("");
    world.sent();
    world.wait(60 * SECOND);
    let ping = world.last("PING ");
    world.server(&ping.replace("PING", ":irc.example.org PONG irc.example.org"));
    world.wait(60 * SECOND);
    world.last("PING ");
    world.wait(29 * SECOND);
    assert_eq!(world.state(), State::Online);
    world.wait(SECOND);
    let State::Waiting { reason, .. } = world.state() else { panic!() };
    assert_eq!(reason, "The server does not answer");
    assert!(world.outputs.contains(&Output::Close(world.connection())));
}

#[test]
fn a_ping_of_the_server_is_answered_at_once() {
    let mut world = World::online("");
    world.join("#rust");
    for _ in 0..9 {
        world.say("#rust", "a");
    }
    world.sent();
    world.server("PING :a b");
    assert_eq!(world.sent(), ["PONG :a b"]);
}

#[test]
fn a_server_that_does_not_open_or_answer_is_left() {
    let mut world = World::new(Settings { host: "nowhere.example".into(), ..settings() });
    world.wait(30 * SECOND);
    assert!(matches!(world.state(), State::Waiting { .. }));
    let mut world = World::new(settings());
    world.wait(60 * SECOND);
    let State::Waiting { reason, .. } = world.state() else { panic!() };
    assert_eq!(reason, "The server did not complete the registration");
}

#[test]
fn the_reason_of_the_server_is_shown() {
    let mut world = World::online("");
    world.server("ERROR :Closing Link: \u{2}Too many\u{202e} connections");
    let State::Waiting { reason, .. } = world.state() else { panic!() };
    assert_eq!(reason, "The server closed the connection. Closing Link: Too many connections");
    let id = world.connection();
    world.client.handle(Input::Closed(id, Closed::Failed("again".into())), world.now);
    assert!(matches!(world.state(), State::Waiting { .. }), "a closed connection does not count");
}

#[test]
fn a_wrong_certificate_is_only_accepted_by_the_user() {
    let mut world = World::new(Settings { host: "nowhere.example".into(), ..settings() });
    let reason = "The certificate is self-signed".to_owned();
    let closed = Closed::Certificate { fingerprint: CERTIFICATE, reason: reason.clone() };
    world.client.handle(Input::Closed(world.connection(), closed), world.now);
    assert_eq!(world.state(), State::Untrusted { fingerprint: CERTIFICATE, reason });
    world.wait(3_600 * SECOND);
    assert_eq!(world.open.len(), 1);
    let network = world.network();
    world.client.trust(network, world.now);
    let outputs: Vec<_> = std::iter::from_fn(|| world.client.output()).collect();
    assert!(outputs.contains(&Output::SaveSettings));
    let trusted = |output: &Output| {
        matches!(output, Output::Connect { certificate: Some(CERTIFICATE), tls: true, .. })
    };
    assert!(outputs.iter().any(trusted));
    assert_eq!(world.client.settings()[0].certificate, Some(CERTIFICATE));
}

#[test]
fn the_user_disconnects_and_connects() {
    let mut world = World::online("");
    world.sent();
    let network = world.network();
    world.client.disconnect(network);
    world.run();
    assert_eq!(world.sent(), ["QUIT"]);
    assert!(world.outputs.contains(&Output::Close(world.connection())));
    assert_eq!(world.state(), State::Stopped);
    world.wait(3_600 * SECOND);
    assert_eq!(world.open.len(), 1);
    world.say("", "/connect");
    assert_eq!(world.open.len(), 2);
    world.say("", "/disconnect");
    assert_eq!(world.state(), State::Stopped);
}

#[test]
fn a_network_is_added_changed_and_removed() {
    let mut world = World::with(Vec::new(), Positions::new());
    let id = world.client.add(with_login(), Some(Secret("cat".into())), world.now);
    world.run();
    let entry = "ada@irc.example.org";
    assert!(world.outputs.contains(&Output::SavePassword(entry.into(), Secret("cat".into()))));
    assert!(world.outputs.contains(&Output::SaveSettings));
    world.register("", "");
    world.outputs.clear();

    let changed = Settings { nick: "ada2".into(), ..with_login() };
    world.client.edit(id, changed, None, world.now);
    world.run();
    assert!(!world.outputs.iter().any(|output| matches!(output, Output::DeletePassword(_))));
    assert_eq!(world.open.len(), 2);
    assert!(world.sent().contains(&"NICK ada2".into()));

    let other = Settings {
        host: "irc.example.net".into(),
        has_password: false,
        login: None,
        ..with_login()
    };
    world.client.edit(id, other, None, world.now);
    world.run();
    assert!(world.outputs.contains(&Output::DeletePassword(entry.into())));
    assert!(!world.sent().iter().any(|line| line.contains("cat")));

    world.outputs.clear();
    world.client.remove(id);
    world.run();
    assert!(world.client.networks().is_empty() && world.client.settings().is_empty());
    assert!(world.outputs.contains(&Output::SaveSettings));
}

#[test]
fn a_line_can_arrive_in_pieces_and_a_long_one_does_not_fill_the_memory() {
    let mut world = World::online("");
    let id = world.connection();
    for piece in ["PI", "NG a\r", "\nPING b\n", &"x".repeat(100_000), "\r\nPING c\r\n", "\n"] {
        world.client.handle(Input::Received(id, piece.into()), world.now);
    }
    world.run();
    let pongs: Vec<_> = world.sent().into_iter().filter(|line| line.starts_with("PONG")).collect();
    assert_eq!(pongs, ["PONG a", "PONG b", "PONG c"]);
}

#[test]
fn the_end_of_the_program_leaves_all_servers() {
    let mut world = World::online("");
    world.sent();
    world.client.stop();
    world.run();
    assert_eq!(world.sent(), ["QUIT"]);
}
