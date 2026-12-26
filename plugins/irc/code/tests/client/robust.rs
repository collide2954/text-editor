use proptest::prelude::*;
use wasm_plugin_irc::Settings;

use crate::world::{World, settings};

const CAPS: &str = "batch draft/chathistory draft/read-marker echo-message labeled-response \
                    message-tags server-time";

/// Lines that are almost those of a server.
fn line() -> impl Strategy<Value = String> {
    let word = prop_oneof![
        Just("ada".to_owned()),
        Just("ben".to_owned()),
        Just("#rust".to_owned()),
        Just("+h".to_owned()),
        Just("-h".to_owned()),
        Just("chathistory".to_owned()),
        Just("*".to_owned()),
        Just("timestamp=2026-12-25T14:02:00.000Z".to_owned()),
        "[+-][ovkl]{1,3}",
        "[^ \\r\\n]{0,6}",
    ];
    let command = prop_oneof![
        proptest::sample::select(vec![
            "PRIVMSG",
            "NOTICE",
            "JOIN",
            "PART",
            "QUIT",
            "NICK",
            "KICK",
            "MODE",
            "TOPIC",
            "INVITE",
            "AWAY",
            "BATCH",
            "MARKREAD",
            "CAP",
            "BOUNCER",
            "FAIL",
            "CHATHISTORY",
            "PONG",
        ])
        .prop_map(String::from),
        "[0-9]{3}",
    ];
    let tag = prop_oneof![Just(""), Just("@batch=h "), Just("@label=1 "), Just("@time=x ")];
    let words = proptest::collection::vec(word, 0..5);
    let source = prop_oneof![Just(""), Just(":ada!a@b "), Just(":ben!b@b "), Just(":a.example ")];
    (tag, source, command, words).prop_map(|(tag, source, command, words)| {
        format!("{tag}{source}{command} {}", words.join(" "))
    })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(200))]

    #[test]
    fn no_line_of_a_server_causes_a_panic(lines in proptest::collection::vec(line(), 0..60)) {
        let mut world = World::new(Settings { channels: vec!["#rust".into()], ..settings() });
        world.register(CAPS, "PREFIX=(ov)@+");
        world.join("#rust");
        for (count, line) in lines.iter().enumerate() {
            world.server(line);
            if count % 7 == 0 {
                let _ = world.client.say(world.id(""), "/msg ben hi", world.now);
                world.run();
            }
            world.wait(3_000);
        }
        for chat in world.client.networks()[0].chats() {
            for message in chat.history.messages() {
                prop_assert!(!message.text.contains(char::is_control));
                prop_assert!(!message.sender.contains(char::is_control));
            }
        }
    }

    #[test]
    fn no_input_of_the_user_sends_two_commands(text in "(/[a-z]{1,6} |//)?(\\PC|[\\r\\n]){0,40}") {
        let mut world = World::online("");
        world.join("#rust");
        // The harness checks that each output is one line.
        let _ = world.client.say(world.id("#rust"), &text, world.now);
        let _ = world.client.complete(world.id("#rust"), &text);
        world.run();
    }
}
