use wasm_plugin_irc::{Change, Kind, Problem};

use crate::world::{SECOND, World, at};

#[test]
fn a_message_of_a_person_opens_a_conversation() {
    let mut world = World::online("");
    world.changes();
    world.server(":ben!b@ben.example PRIVMSG ada :hi \u{3}04there\u{202e}");
    assert_eq!(world.rows("ben"), ["ben: hi there"]);
    let chat = world.chat("ben");
    assert!(chat.has_news() && chat.history.unread() == 1);
    assert_eq!(world.client.news(), 1);
    let last = chat.history.last().unwrap().id;
    let id = chat.id;
    assert_eq!(world.main_changes(), [Change::Message { chat: id, message: last }]);
    world.client.see(id, last, world.now);
    assert_eq!(world.client.news(), 0);
}

#[test]
fn a_channel_needs_attention_only_with_the_nick_of_the_user() {
    let mut world = World::online("");
    world.join("#rust");
    world.server(":ben!b@ben.example PRIVMSG #rust :Canada is large");
    assert_eq!((world.chat("#rust").history.unread(), world.client.news()), (1, 0));
    world.server(":ben!b@ben.example PRIVMSG #rust :ADA: hello");
    assert_eq!((world.chat("#rust").history.unread(), world.client.news()), (2, 1));
    world.say("#rust", "hello");
    assert_eq!(world.client.news(), 0, "an answer means that the user has read the messages");
}

#[test]
fn actions_notices_and_requests_have_their_own_forms() {
    let mut world = World::online("");
    world.join("#rust");
    world.server(
        ":ben!b@b PRIVMSG #rust :\u{1}ACTION waves\u{1}
         :ben!b@b NOTICE #rust :note
         :ben!b@b PRIVMSG #rust :\u{1}VERSION\u{1}
         :ben!b@b PRIVMSG ada :\u{1}DCC SEND a 1 2 3\u{1}",
    );
    let kinds: Vec<_> = world.chat("#rust").history.messages().map(|own| own.kind).collect();
    assert_eq!(kinds, [Kind::Action, Kind::Notice]);
    assert!(!world.has_chat("ben"), "a request is no conversation");
    assert_eq!(world.sent(), [""; 0], "the client does not answer it");
}

#[test]
fn a_notice_of_a_service_is_with_the_messages_of_the_server() {
    let mut world = World::online("");
    world.server(":NickServ!s@services.example NOTICE ada :This nick is registered");
    assert_eq!(world.rows("").last().unwrap(), "NickServ: This nick is registered");
    assert_eq!(world.client.news(), 0);
    world.say("", "/msg NickServ help");
    world.server(":NickServ!s@services.example NOTICE ada :Help");
    assert_eq!(world.rows("NickServ"), ["ada: help", "NickServ: Help"]);
}

#[test]
fn a_message_is_shown_when_it_is_written() {
    let mut world = World::online("");
    world.join("#rust");
    world.writes = false;
    world.changes();
    let id = world.say("#rust", "hi").unwrap();
    assert_eq!((world.sent(), world.rows("#rust").len()), (vec!["PRIVMSG #rust hi".into()], 0));
    world.client.handle(wasm_plugin_irc::Input::Written(world.connection()), world.now);
    world.run();
    assert_eq!(world.rows("#rust"), ["ada: hi"]);
    assert!(world.main_changes().contains(&Change::Sent(id)));
}

#[test]
fn a_message_is_shown_once_when_the_server_sends_it_back() {
    for (caps, label) in
        [("echo-message", ""), ("batch echo-message labeled-response", "@label=1 ")]
    {
        let mut world = World::online(caps);
        world.join("#rust");
        world.changes();
        let id = world.say("#rust", "hi").unwrap();
        assert_eq!(world.sent(), [format!("{label}PRIVMSG #rust hi")]);
        assert_eq!(world.rows("#rust"), [""; 0]);
        world.server(&format!("{label}:ada!a@ada.example PRIVMSG #rust hi"));
        assert_eq!(world.rows("#rust"), ["ada: hi"]);
        assert!(world.main_changes().contains(&Change::Sent(id)));
        // Another client of the user has sent the same.
        world.server(":ada!a@ada.example PRIVMSG #rust hi");
        assert_eq!(world.rows("#rust"), ["ada: hi", "ada: hi"]);
    }
}

#[test]
fn a_message_from_another_client_is_in_the_right_conversation() {
    let mut world = World::online("echo-message");
    world.server(":ada!a@ada.example PRIVMSG ben :from the phone");
    assert_eq!(world.rows("ben"), ["ada: from the phone"]);
    assert_eq!(world.client.news(), 0);
    world.server(":ada!a@ada.example PRIVMSG ada :a note");
    assert_eq!(world.rows("ada"), ["ada: a note"]);
}

#[test]
fn a_long_message_is_split_so_that_the_others_receive_all_of_it() {
    let mut world = World::online("");
    world.join("#rust");
    let text = "\u{e9}\u{e8}\u{ea} ".repeat(200);
    let id = world.say("#rust", &text).unwrap();
    let lines = world.sent();
    assert!(lines.len() > 2);
    for line in &lines {
        // The server adds the name of the user.
        assert!(format!(":ada!a@ada.example {line}\r\n").len() <= 512);
        assert!(line.ends_with('\u{ea}'), "a part ends after a word");
    }
    let sent: String =
        lines.iter().map(|line| line.trim_start_matches("PRIVMSG #rust :")).collect();
    assert_eq!(sent.replace(' ', ""), text.replace(' ', ""));
    let count = world.changes().iter().filter(|change| **change == Change::Sent(id)).count();
    assert_eq!(count, 1);
}

#[test]
fn each_line_is_a_message_and_a_slash_can_start_a_text() {
    let mut world = World::online("");
    world.join("#rust");
    world.say("#rust", "one\r\n\n  \n two\n");
    world.say("#rust", "//join is a command");
    let expected =
        ["PRIVMSG #rust one", "PRIVMSG #rust : two", "PRIVMSG #rust :/join is a command"];
    assert_eq!(world.sent(), expected);
}

#[test]
fn many_messages_wait_for_the_limit_of_the_server() {
    let mut world = World::online("");
    world.wait(10 * SECOND);
    world.join("#rust");
    world.wait(10 * SECOND);
    for number in 0..7 {
        world.say("#rust", &number.to_string());
    }
    assert_eq!(world.sent().len(), 5);
    world.wait(4 * SECOND);
    assert_eq!(world.sent(), ["PRIVMSG #rust 5", "PRIVMSG #rust 6"]);
    let mut world = World::new(crate::world::settings());
    world.register("", "soju.im/SAFERATE");
    world.join("#rust");
    for _ in 0..50 {
        world.say("#rust", "a");
    }
    assert_eq!(world.sent().len(), 50);
}

#[test]
fn a_lost_connection_returns_what_was_not_sent() {
    let mut world = World::online("");
    world.wait(10 * SECOND);
    world.join("#rust");
    world.wait(10 * SECOND);
    let text = "a\nb\nc\nd\ne\nf\ng";
    let id = world.say("#rust", text).unwrap();
    world.changes();
    world.lose();
    let expected = Change::NotSent {
        id,
        reason: "The connection was lost".into(),
        rest: "f\ng".into(),
        is_unsure: false,
    };
    assert!(world.changes().contains(&expected));
    assert_eq!(world.rows("#rust").len(), 5);
}

#[test]
fn a_message_without_a_confirmation_is_unsure() {
    let mut world = World::online("echo-message");
    world.join("#rust");
    let id = world.say("#rust", "/me waves").unwrap();
    assert_eq!(world.sent(), ["PRIVMSG #rust :\u{1}ACTION waves\u{1}"]);
    world.changes();
    world.lose();
    let not_sent = |changes: Vec<Change>| {
        changes.into_iter().find_map(|change| match change {
            Change::NotSent { id, rest, is_unsure, .. } => Some((id, rest, is_unsure)),
            _ => None,
        })
    };
    assert_eq!(not_sent(world.changes()), Some((id, "/me waves".into(), true)));

    let mut world = World::online("echo-message");
    world.join("#rust");
    let id = world.say("#rust", "hi").unwrap();
    world.wait(59 * SECOND);
    world.server("PONG");
    assert_eq!(not_sent(world.changes()), None);
    world.wait(SECOND);
    assert_eq!(not_sent(world.changes()), Some((id, "hi".into(), true)));
}

#[test]
fn a_refused_message_returns_with_the_reason() {
    for (caps, label) in
        [("echo-message", ""), ("batch echo-message labeled-response", "@label=1 ")]
    {
        let mut world = World::online(caps);
        world.join("#rust");
        let id = world.say("#rust", "hi").unwrap();
        world.changes();
        world.server(&format!("{label}:irc.example.org 404 ada #rust :Cannot send to channel"));
        let expected = Change::NotSent {
            id,
            reason: "Cannot send to channel".into(),
            rest: "hi".into(),
            is_unsure: false,
        };
        assert_eq!(world.main_changes(), [expected]);
        assert_eq!(world.rows("#rust"), [""; 0]);
    }
    let mut world = World::online("");
    world.join("#rust");
    world.say("#rust", "hi");
    world.server(":irc.example.org 404 ada #rust :Cannot send to channel");
    assert_eq!(world.rows("#rust"), ["ada: hi", "#rust: Cannot send to channel"]);
}

#[test]
fn messages_without_a_window_stay_unread() {
    let mut world = World::online("");
    world.client.handle(wasm_plugin_irc::Input::Watched(false), world.now);
    world.run();
    world.server(":ben!b@b PRIVMSG ada :are you there?");
    world.client.handle(wasm_plugin_irc::Input::Watched(true), world.now);
    assert_eq!((world.client.news(), world.rows("ben").len()), (1, 1));
}

#[test]
fn a_text_is_not_possible_everywhere() {
    let mut world = World::online("");
    world.join("#rust");
    let server = world.id("");
    let channel = world.id("#rust");
    let say = |world: &mut World, chat, text: &str| world.client.say(chat, text, world.now);
    assert_eq!(say(&mut world, server, "hi"), Err(Problem::NotInServer));
    assert_eq!(say(&mut world, channel, "  "), Err(Problem::Empty));
    world.server(":ada!a@b PART #rust");
    assert_eq!(say(&mut world, channel, "hi"), Err(Problem::NotJoined));
    world.lose();
    assert_eq!(say(&mut world, channel, "hi"), Err(Problem::Offline));
    assert_eq!(say(&mut world, channel, "/topic hi"), Err(Problem::Offline));
}

#[test]
fn a_password_for_a_service_is_never_shown() {
    for caps in ["", "echo-message"] {
        let mut world = World::online(caps);
        world.say("", "/msg NickServ identify cat");
        assert_eq!(world.sent().last().unwrap(), "PRIVMSG NickServ :identify cat");
        world.server(":ada!a@b PRIVMSG NickServ :identify cat");
        assert!(world.rows("NickServ").iter().all(|row| row == "ada: identify (hidden)"));
        assert!(!format!("{:?}", world.client.networks()).contains("identify cat"));
    }
}

#[test]
fn the_time_of_the_server_counts_unless_it_is_wrong() {
    let mut world = World::online("server-time");
    world.join("#rust");
    world.server(&format!(
        "@time={} :ben!b@b PRIVMSG #rust :a\n@time={} :ben!b@b PRIVMSG #rust :b",
        at(2),
        at(900_000)
    ));
    let times: Vec<_> = world.chat("#rust").history.messages().map(|own| own.time).collect();
    assert_eq!(times, [world.now + 2 * SECOND, world.now]);
}

#[test]
fn another_account_with_the_same_nick_is_told() {
    let mut world = World::online("account-tag");
    world.server(
        "@account=ben :ben!b@b PRIVMSG ada :a
         @account=ben :ben!b@b PRIVMSG ada :b
         :ben!b@b PRIVMSG ada :c
         @account=eve :ben!b@b PRIVMSG ada :d",
    );
    let expected =
        ["ben: a", "ben: b", "ben is not logged in", "ben: c", "ben is logged in as eve", "ben: d"];
    assert_eq!(world.rows("ben"), expected);
}

/// The rest of an input goes back to the chat of the user, where it must not become something else.
#[test]
fn the_rest_of_a_command_starts_with_the_command() {
    for input in ["//foo", "/msg ben one\ntwo", "/notice ben one", "/me waves"] {
        let mut world = World::online("echo-message");
        world.join("#rust");
        world.say("#rust", input);
        world.lose();
        let changes = world.changes();
        let rest = changes.iter().find_map(|change| match change {
            Change::NotSent { rest, .. } => Some(rest.as_str()),
            _ => None,
        });
        assert_eq!(rest, Some(input));
    }
}
