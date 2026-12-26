use text_editor_interface::ConnectionId;
use wasm_plugin_irc::{Closed, Fingerprint, Input, Output, Settings, State};

use crate::world::{SECOND, World, at, with_login};

const SOJU: &str = "batch draft/chathistory draft/pre-away draft/read-marker echo-message \
                    labeled-response message-tags server-time soju.im/bouncer-networks \
                    soju.im/bouncer-networks-notify";

/// Registers the connection of the bouncer or of one of its networks.
fn register(world: &mut World, connection: ConnectionId, properties: &str) {
    world.server_of(
        connection,
        &format!(
            ":soju CAP * LS :sasl {SOJU}
             :soju CAP * ACK :sasl {SOJU}
             AUTHENTICATE +
             :soju 903 ada :Successful
             :soju 001 ada :Welcome to soju
             :soju 005 ada {properties} :are supported
             :soju 422 ada :None"
        ),
    );
}

fn with_networks() -> World {
    let mut world = World::new(with_login());
    let root = world.connection();
    register(&mut world, root, "CASEMAPPING=ascii");
    world.server_of(
        root,
        "BATCH +n soju.im/bouncer-networks
         @batch=n BOUNCER NETWORK 7 name=Red\\sNet;state=connected;host=irc.example.net
         @batch=n BOUNCER NETWORK 9 name=Blue;state=disconnected;error=No\\sroute
         BATCH -n",
    );
    world
}

fn names(world: &World) -> Vec<String> {
    world.client.networks().iter().map(|network| network.name().to_owned()).collect()
}

#[test]
fn each_network_of_soju_has_its_own_connection() {
    let mut world = with_networks();
    assert_eq!(names(&world), ["Example", "Blue", "Red Net"]);
    assert_eq!(world.open.len(), 3);
    for (index, id) in [(1, "7"), (2, "9")] {
        let connection = world.open[index].0;
        register(&mut world, connection, &format!("BOUNCER_NETID={id} soju.im/SAFERATE"));
        let lines = std::mem::take(world.lines(connection));
        let bind = lines.iter().position(|line| *line == format!("BOUNCER BIND {id}")).unwrap();
        assert_eq!(lines[bind + 1], "CAP END");
        assert!(lines[bind - 1].starts_with("AUTHENTICATE"), "after the login");
    }
    let states: Vec<_> = world.client.networks().iter().map(|own| own.state()).collect();
    assert_eq!(states, [State::Online, State::Unreachable("No route".into()), State::Online]);
    let root = world.open[0].0;
    world.server_of(root, "BOUNCER NETWORK 9 state=connected;error=");
    assert_eq!(world.client.networks()[1].state(), State::Online);
    assert_eq!(world.client.settings().len(), 1, "the bouncer stores its networks");
}

#[test]
fn a_network_does_not_have_networks_itself() {
    let mut world = with_networks();
    let red = world.open[1].0;
    register(&mut world, red, "BOUNCER_NETID=7");
    // The bouncer sends the list to each connection.
    world.server_of(red, "BOUNCER NETWORK 9 name=Blue\nBOUNCER NETWORK 11 name=Green");
    assert_eq!(names(&world), ["Example", "Blue", "Red Net"]);
    let root = world.open[0].0;
    for number in 100..200 {
        world.server_of(root, &format!("BOUNCER NETWORK {number} name={number}"));
    }
    assert_eq!(world.client.networks().len(), 51);
}

#[test]
fn a_login_for_one_network_is_one_network() {
    let mut world = World::new(with_login());
    let connection = world.connection();
    register(&mut world, connection, "BOUNCER_NETID=7");
    world.server("BOUNCER NETWORK 9 name=Blue;state=connected");
    assert_eq!((names(&world), world.open.len()), (vec!["Example".into()], 1));
}

#[test]
fn a_bouncer_stores_the_channels() {
    let mut world = with_networks();
    let red = world.open[1].0;
    register(&mut world, red, "BOUNCER_NETID=7");
    world.lines(red).clear();
    world.server_of(red, ":ada!a@b JOIN #rust");
    assert!(world.client.networks().iter().all(|network| network.settings().channels.is_empty()));
    assert!(world.lines(red).contains(&"CHATHISTORY LATEST #rust * 100".into()));
}

#[test]
fn a_network_that_the_bouncer_removes_disappears() {
    let mut world = with_networks();
    let root = world.open[0].0;
    world.server_of(root, "BOUNCER NETWORK 7 *\nBOUNCER NETWORK 8 *");
    assert_eq!(names(&world), ["Example", "Blue"]);
}

#[test]
fn the_end_of_the_bouncer_connection_stops_all_networks() {
    let mut world = with_networks();
    let red = world.client.networks()[2].id();
    world.client.disconnect(red);
    world.run();
    assert!(world.client.networks().iter().all(|network| network.state() == State::Stopped));
    let network = world.network();
    world.client.remove(network);
    assert!(world.client.networks().is_empty());
}

#[test]
fn a_trusted_certificate_is_the_one_of_all_networks_of_a_bouncer() {
    let mut world = with_networks();
    let [root, red] = [world.open[0].0, world.open[1].0];
    let ids: Vec<_> = world.client.networks().iter().map(|network| network.id()).collect();
    for connection in [root, red] {
        let reason =
            Closed::Certificate { fingerprint: Fingerprint([7; 32]), reason: "Expired".into() };
        world.client.handle(Input::Closed(connection, reason), world.now);
    }
    world.run();
    world.open.clear();
    world.client.trust(ids[2], world.now);
    world.run();
    let networks = world.client.networks();
    assert!(
        networks.iter().all(|network| network.settings().certificate == Some(Fingerprint([7; 32])))
    );
    assert!(world.outputs.contains(&Output::SaveSettings));
    assert_eq!(world.open.len(), 2, "both have a new connection");
    assert!(world.open.iter().all(|(id, _)| *id != root && *id != red));
}

#[test]
fn new_settings_of_a_bouncer_apply_to_its_networks() {
    let mut world = with_networks();
    let root = world.network();
    let settings = Settings { host: "new.example.org".into(), ..with_login() };
    world.client.edit(root, settings, None, world.now);
    world.run();
    assert_eq!(names(&world), ["Example", "Blue", "Red Net"]);
    let networks = world.client.networks();
    assert!(networks.iter().all(|network| network.settings().host == "new.example.org"));
}

#[test]
fn a_bouncer_shows_the_user_as_away_without_a_window() {
    let mut world = with_networks();
    let red = world.open[1].0;
    register(&mut world, red, "BOUNCER_NETID=7");
    world.lines(red).clear();
    world.client.handle(Input::Watched(false), world.now);
    world.client.handle(Input::Watched(true), world.now);
    world.run();
    assert_eq!(*world.lines(red), ["AWAY *", "AWAY"]);
}

#[test]
fn a_server_with_capabilities_of_znc_is_no_bouncer() {
    let mut world = World::new(with_login());
    world.server("CAP * LS :draft/chathistory znc.in/playback znc.in/self-message");
    assert_eq!(world.last("CAP REQ"), "CAP REQ :draft/chathistory znc.in/self-message");
    world.server("CAP * ACK :draft/chathistory znc.in/self-message\n001 ada :Hi\n422 ada :None");
    world.server(":ada!a@b JOIN #rust");
    assert_eq!(world.client.networks()[0].settings().channels, ["#rust"]);
}

/// The capabilities of ZNC with the module `playback`.
const ZNC: &str = "batch echo-message server-time znc.in/batch znc.in/playback znc.in/self-message \
                   znc.in/server-time-iso";

/// Registers at ZNC, which sends the messages from its memory after the channels.
fn register_znc(world: &mut World, messages: &[(i64, &str, &str)]) {
    world.server(&format!(":irc.znc.in CAP * LS :{ZNC}\n:irc.znc.in CAP * ACK :{ZNC}"));
    // The server has sent the welcome long before.
    world.server(&format!(
        "@time={} :irc.example.org 001 ada :Welcome
         :irc.example.org 422 ada :None
         :ada!a@b JOIN #rust
         :znc.in BATCH +r znc.in/playback #rust",
        at(-500)
    ));
    for (time, nick, text) in messages {
        world.server(&format!("@batch=r;time={} :{nick}!x@x PRIVMSG #rust :{text}", at(*time)));
    }
    world.server(":znc.in BATCH -r");
}

#[test]
fn znc_sends_what_was_missed_after_the_last_line() {
    let mut world = World::new(with_login());
    register_znc(&mut world, &[(-60, "ben", "ok"), (-59, "ben", "ok")]);
    let sent = world.sent();
    assert!(sent.contains(&"PASS ada:cat".into()), "{sent:?}");
    assert_eq!(sent.last().unwrap(), "PRIVMSG *playback :play * 0");
    assert_eq!(world.rows("#rust"), ["ben: ok", "ben: ok"], "two equal messages are two");
    assert_eq!(world.client.networks()[0].settings().channels, [""; 0]);
    world.server(&format!(
        ":znc.in BATCH +q znc.in/playback ben
         @batch=q;time={} :ada!a@b PRIVMSG ben :from the phone
         @batch=q;time={} :ben!b@b PRIVMSG ada :hi
         :znc.in BATCH -q",
        at(-50),
        at(-40)
    ));
    assert_eq!(world.rows("ben"), ["ada: from the phone", "ben: hi"]);
    assert_eq!(world.client.news(), 1);

    world.server(&format!("@time={} :ben!b@b PRIVMSG #rust :hi", at(1)));
    world.lose();
    world.wait(4 * SECOND);
    let known = [(-60, "ben", "ok"), (-59, "ben", "ok"), (1, "ben", "hi")];
    register_znc(&mut world, &[&known[..], &[(3, "ben", "missed")]].concat());
    let since = world.now / SECOND - 3;
    assert_eq!(world.last("PRIVMSG"), format!("PRIVMSG *playback :play * {since}"));
    assert_eq!(world.rows("#rust"), ["ben: ok", "ben: ok", "ben: hi", "ben: missed"]);
    assert_eq!(world.chat("#rust").history.unread(), 4);
}
