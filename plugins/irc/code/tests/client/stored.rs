use wasm_plugin_irc::{Change, Input, Positions};

use crate::world::{SECOND, World, at, settings};

const CAPS: &str = "batch draft/chathistory message-tags server-time";

/// Returns the lines of an answer with stored messages.
fn batch(target: &str, messages: &[(i64, &str, &str)]) -> String {
    let mut lines = vec![format!(":irc.example.org BATCH +h chathistory {target}")];
    for (time, nick, text) in messages {
        let to = if target.starts_with('#') || *nick == "ada" { target } else { "ada" };
        lines.push(format!("@batch=h;time={} :{nick}!x@x PRIVMSG {to} :{text}", at(*time)));
    }
    lines.push(":irc.example.org BATCH -h".into());
    lines.join("\n")
}

#[test]
fn a_channel_starts_with_its_newest_messages() {
    let mut world = World::online(CAPS);
    world.say("", "/join #rust");
    world.sent();
    world.server(":ada!a@b JOIN #rust");
    assert_eq!(world.sent(), ["CHATHISTORY LATEST #rust * 100"]);
    assert!(world.chat("#rust").is_loading());
    world.server(&format!("@time={} :cara!c@c PRIVMSG #rust :new", at(5)));
    world.server(&batch("#rust", &[(-60, "ben", "a"), (-50, "ada", "b"), (5, "cara", "new")]));
    assert_eq!(world.rows("#rust"), ["ben: a", "ada: b", "cara: new"]);
    assert_eq!(world.chat("#rust").history.unread(), 1, "only the message after the join is new");
    assert!(!world.chat("#rust").is_loading());
}

#[test]
fn older_messages_follow_on_request_until_the_start() {
    let mut world = World::online(CAPS);
    world.join("#rust");
    world.server(&batch("#rust", &[(-60, "ben", "b")]));
    let id = world.id("#rust");
    world.changes();
    assert!(world.client.load_older(id, world.now) && world.client.load_older(id, world.now));
    world.run();
    assert_eq!(world.sent(), [format!("CHATHISTORY BEFORE #rust timestamp={} 100", at(-60))]);
    world.server(&batch("#rust", &[(-90, "ben", "a")]));
    assert_eq!(world.rows("#rust"), ["ben: a", "ben: b"]);
    assert!(world.changes().contains(&Change::History(id)));
    assert_eq!(world.chat("#rust").history.unread(), 0);
    world.client.load_older(id, world.now);
    world.server(&batch("#rust", &[]));
    assert!(world.chat("#rust").history.is_start());
    assert!(!world.client.load_older(id, world.now));
}

#[test]
fn a_page_without_messages_requests_the_next_one() {
    let mut world = World::online(CAPS);
    world.join("#rust");
    world.server(&batch("#rust", &[(-60, "HistServ", "ben joined"), (-50, "ben", "b")]));
    assert_eq!(world.rows("#rust"), ["ben: b"]);
    let id = world.id("#rust");
    world.client.load_older(id, world.now);
    world.run();
    world.changes();
    let request = |time| format!("CHATHISTORY BEFORE #rust timestamp={} 100", at(time));
    assert_eq!(world.sent(), [request(-60)], "the oldest line counts");
    world
        .server(&batch("#rust", &[(-90, "HistServ", "ben left"), (-70, "HistServ", "ben joined")]));
    assert_eq!(world.sent(), [request(-90)]);
    assert!(world.chat("#rust").is_loading() && world.changes().is_empty());
    world.server(&batch("#rust", &[(-99, "ben", "a")]));
    assert_eq!(world.rows("#rust"), ["ben: a", "ben: b"]);
}

#[test]
fn no_message_is_doubled_or_missing_after_the_connection_was_lost() {
    let mut world = World::online(CAPS);
    world.join("#rust");
    world.server(&batch("#rust", &[(-60, "ben", "a"), (-50, "ben", "a")]));
    world.server(&format!("@time={} :ben!b@b PRIVMSG #rust :b", at(1)));
    world.lose();
    world.wait(4 * SECOND);
    world.register(CAPS, "CHATHISTORY=200");
    world.sent();
    world.server(":ada!a@b JOIN #rust");
    assert_eq!(world.sent(), [format!("CHATHISTORY LATEST #rust timestamp={} 200", at(1))]);
    world.server(&batch("#rust", &[(1, "ben", "b"), (2, "ben", "missed"), (3, "ben", "ada?")]));
    assert_eq!(world.rows("#rust"), ["ben: a", "ben: a", "ben: b", "ben: missed", "ben: ada?"]);
    assert_eq!((world.chat("#rust").history.unread(), world.client.news()), (3, 1));
}

#[test]
fn a_long_gap_replaces_the_messages_before_it() {
    let mut world = World::new(settings());
    world.register(CAPS, "CHATHISTORY=2");
    world.join("#rust");
    world.server(&batch("#rust", &[(-60, "ben", "a")]));
    world.lose();
    world.wait(4 * SECOND);
    world.register(CAPS, "CHATHISTORY=2");
    world.server(":ada!a@b JOIN #rust");
    world.server(&batch("#rust", &[(8, "ben", "y"), (9, "ben", "z")]));
    assert_eq!(world.rows("#rust"), ["ben: y", "ben: z"], "others before them are missing");
}

#[test]
fn conversations_from_the_time_without_a_connection_appear() {
    let caps = "batch draft/chathistory draft/read-marker message-tags server-time";
    let mut world = World::online(caps);
    let request = world.last("CHATHISTORY");
    assert!(request.starts_with("CHATHISTORY TARGETS timestamp="), "{request}");
    world.sent();
    world.server(&format!(
        "BATCH +t draft/chathistory-targets
         @batch=t CHATHISTORY TARGETS ben {}
         @batch=t CHATHISTORY TARGETS #rust {}
         BATCH -t",
        at(-60),
        at(-50)
    ));
    assert_eq!(world.sent()[..], ["MARKREAD ben", "CHATHISTORY LATEST ben * 100"]);
    world.server(&format!("MARKREAD ben timestamp={}", at(-70)));
    world.server(&batch("ben", &[(-80, "ben", "a"), (-75, "ada", "b"), (-60, "ben", "c")]));
    assert_eq!(world.rows("ben"), ["ben: a", "ada: b", "ben: c"]);
    assert_eq!((world.chat("ben").history.unread(), world.client.news()), (1, 1));
    assert!(!world.has_chat("#rust"));
}

#[test]
fn the_read_position_goes_to_the_server_and_comes_from_other_clients() {
    let mut world = World::online("draft/read-marker message-tags server-time");
    world.join("#rust");
    for second in 1..=3 {
        world.server(&format!("@time={} :ben!b@b PRIVMSG #rust :ada {second}", at(second)));
    }
    world.server(&format!(":irc.example.org MARKREAD #rust timestamp={}", at(2)));
    assert_eq!(world.chat("#rust").history.unread(), 1);
    let (id, last) = (world.id("#rust"), world.chat("#rust").history.last().unwrap().id);
    world.client.see(id, last, world.now);
    world.client.see(id, last, world.now);
    world.run();
    assert_eq!(world.sent(), [format!("MARKREAD #rust timestamp={}", at(3))]);
    world.server(":irc.example.org MARKREAD #rust *");
    assert_eq!(world.chat("#rust").history.unread(), 0);
}

#[test]
fn the_read_position_is_saved_if_the_server_does_not_store_it() {
    let mut world = World::online("server-time");
    world.server(&format!("@time={} :ben!b@b PRIVMSG ada :a", at(1)));
    let (id, last) = (world.id("ben"), world.chat("ben").history.last().unwrap().id);
    world.client.see(id, last, world.now);
    world.outputs.clear();
    world.wait(10 * SECOND);
    assert!(world.outputs.contains(&wasm_plugin_irc::Output::SavePositions));
    let positions = world.client.positions().clone();
    assert_eq!(positions["Example"]["ben"], world.now - 9 * SECOND);

    let mut world = World::with(vec![settings()], positions);
    world.register(CAPS, "");
    world.server(&format!(
        "BATCH +t draft/chathistory-targets
         @batch=t CHATHISTORY TARGETS ben {}
         BATCH -t",
        at(60)
    ));
    world.server(&batch("ben", &[(1, "ben", "a"), (60, "ben", "b")]));
    assert_eq!(world.chat("ben").history.unread(), 1);
}

#[test]
fn a_failed_request_for_old_messages_ends() {
    let mut world = World::online(CAPS);
    world.join("#rust");
    let id = world.id("#rust");
    world.changes();
    world.server("FAIL CHATHISTORY MESSAGE_ERROR LATEST #rust :The store does not work");
    assert!(!world.chat("#rust").is_loading());
    assert!(world.changes().contains(&Change::History(id)));
    assert_eq!(world.rows("#rust"), ["No older messages. The store does not work"]);
}

#[test]
fn an_open_batch_does_not_fill_the_memory() {
    let mut world = World::online(CAPS);
    world.join("#rust");
    world.server("BATCH +h chathistory #rust");
    for _ in 0..6_000 {
        world.server("@batch=h :ben!b@b PRIVMSG #rust :a");
    }
    world.server("BATCH -h\nBATCH -h\nBATCH -x");
    assert_eq!(world.rows("#rust").len(), 5_000);
}

#[test]
fn positions_are_saved_when_the_last_window_closes() {
    let mut world = World::with(vec![settings()], Positions::new());
    world.register("", "");
    world.server(":ben!b@b PRIVMSG ada :a");
    let (id, last) = (world.id("ben"), world.chat("ben").history.last().unwrap().id);
    world.client.see(id, last, world.now);
    world.client.handle(Input::Watched(false), world.now);
    world.run();
    assert!(world.outputs.contains(&wasm_plugin_irc::Output::SavePositions));
}
