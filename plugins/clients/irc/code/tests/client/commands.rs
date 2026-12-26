use wasm_plugin_irc::{COMMANDS, Problem};

use crate::world::World;

#[test]
fn each_command_sends_its_line() {
    let mut world = World::online("");
    world.join("#rust");
    for (text, line) in [
        ("/me waves", "PRIVMSG #rust :\u{1}ACTION waves\u{1}"),
        ("/msg ben hi  there", "PRIVMSG ben :hi  there"),
        ("/notice #rust hi", "NOTICE #rust hi"),
        ("/JOIN #a,#b", "JOIN #a,#b"),
        ("/topic New topic", "TOPIC #rust :New topic"),
        ("/topic", "TOPIC #rust"),
        ("/names", "NAMES #rust"),
        ("/nick ada2", "NICK ada2"),
        ("/kick ben", "KICK #rust ben"),
        ("/kick ben bad words", "KICK #rust ben :bad words"),
        ("/mode +o ben", "MODE #rust +o ben"),
        ("/mode", "MODE #rust"),
        ("/invite ben", "INVITE ben #rust"),
        ("/invite ben #a", "INVITE ben #a"),
        ("/whois ben", "WHOIS ben ben"),
        ("/away", "AWAY Away"),
        ("/away Lunch time", "AWAY :Lunch time"),
        ("/back", "AWAY"),
        ("/quote VERSION", "VERSION"),
        ("/part See you", "PART #rust :See you"),
    ] {
        world.wait(10_000);
        world.server("PONG");
        world.sent();
        world.say("#rust", text);
        assert_eq!(world.sent(), [line], "{text}");
    }
}

#[test]
fn a_wrong_command_is_not_sent() {
    let mut world = World::online("");
    world.join("#rust");
    let (server, channel) = (world.id(""), world.id("#rust"));
    for (chat, text, problem) in [
        (channel, "/home/ada", Problem::UnknownCommand("home/ada".into())),
        (channel, "/", Problem::UnknownCommand(String::new())),
        (channel, "/join", Problem::Usage("/join CHANNEL [KEY]".into())),
        (channel, "/msg ben", Problem::Usage("/msg NICK TEXT".into())),
        (channel, "/msg a,b hi", Problem::Usage("/msg NICK TEXT".into())),
        (server, "/topic", Problem::NoChannel),
        (server, "/me waves", Problem::NotInServer),
        (server, "/part", Problem::NoChannel),
    ] {
        assert_eq!(world.client.say(chat, text, world.now), Err(problem), "{text}");
    }
    world.run();
    assert_eq!(world.sent(), [""; 0]);
}

#[test]
fn the_answers_are_where_the_command_was() {
    let mut world = World::online("");
    world.join("#rust");
    world.say("#rust", "/whois ben");
    world.server(
        ":irc.example.org 311 ada ben b ben.example * :Ben Example
         :irc.example.org 318 ada ben :End of the list",
    );
    assert_eq!(world.rows("#rust"), ["ben b ben.example *: Ben Example"]);
    world.say("#rust", "/names");
    world.server(
        ":irc.example.org 353 ada = #rust :@ada ben
         :irc.example.org 366 ada #rust :End",
    );
    assert_eq!(world.rows("#rust").last().unwrap(), "2 people: @ada, ben");
    world.say("#rust", "/topic");
    world.server(":irc.example.org 332 ada #rust :About Rust");
    assert_eq!(world.rows("#rust").last().unwrap(), "The topic is: About Rust");
    world.wait(11_000);
    world.server(":irc.example.org 381 ada :You are an operator");
    assert_eq!(world.rows("").last().unwrap(), "You are an operator");
}

#[test]
fn a_nick_that_is_taken_is_told_after_the_command() {
    let mut world = World::online("");
    world.say("", "/nick ben");
    world.server(":irc.example.org 433 ada ben :Nickname is already in use");
    assert_eq!(world.rows("").last().unwrap(), "ben: Nickname is already in use");
    assert_eq!(world.client.networks()[0].nick(), "ada");
}

#[test]
fn the_last_word_of_the_input_is_completed() {
    let mut world = World::online("");
    world.join("#rust");
    world.server(
        ":bea!b@b JOIN #rust
         :ben!b@b PRIVMSG #rust :a
         :\u{e9}va!e@e JOIN #rust",
    );
    let complete = |text: &str| {
        let completion = world.client.complete(world.id("#rust"), text);
        (completion.start, completion.words)
    };
    let words = |list: &[&str]| list.iter().map(|word| (*word).to_owned()).collect::<Vec<_>>();
    assert_eq!(complete("BE"), (0, words(&["ben: ", "bea: "])), "who spoke last is first");
    assert_eq!(complete("hi be"), (3, words(&["ben ", "bea "])));
    assert_eq!(complete("\u{e9} \u{e9}"), (3, words(&["\u{e9}va "])));
    assert_eq!(complete("see #r"), (4, words(&["#rust "])));
    assert_eq!(complete("/no"), (0, words(&["/notice "])));
    assert_eq!(complete("ada"), (0, Vec::new()), "nobody writes to the own nick");
    assert_eq!(
        complete("/m").1.len(),
        COMMANDS.iter().filter(|(own, _)| own.starts_with('m')).count()
    );
}
