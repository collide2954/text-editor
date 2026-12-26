use wasm_plugin_irc::{Change, Output};

use crate::world::{SECOND, World, settings};

fn members(world: &World, channel: &str) -> Vec<String> {
    let members = world.chat(channel).members();
    members.map(|member| format!("{}{}", member.signs, member.nick)).collect()
}

#[test]
fn a_channel_opens_when_the_server_confirms_it() {
    let mut world = World::online("");
    world.say("", "/join rust cat");
    assert_eq!(world.last("JOIN"), "JOIN #rust cat");
    assert!(!world.has_chat("#rust"));
    world.changes();
    world.server(
        ":ada!a@b JOIN #Rust
         :irc.example.org 332 ada #rust :About Rust
         :irc.example.org 353 ada = #rust :@+ada ben
         :irc.example.org 353 ada = #rust :+cara!c@d
         :irc.example.org 366 ada #rust :End",
    );
    let id = world.id("#Rust");
    assert_eq!(world.main_changes(), [Change::Opened(id)]);
    assert_eq!(world.chat("#Rust").topic, "About Rust");
    assert_eq!(members(&world, "#Rust"), ["@+ada", "ben", "+cara"]);
    assert_eq!(world.rows("#Rust"), [""; 0]);
    world.client.open_chat(world.network(), "#RUST", world.now).unwrap();
    world.run();
    assert_eq!(world.main_changes(), [Change::Opened(id)], "the user is in it already");
}

#[test]
fn a_channel_that_refuses_the_user_gives_the_reason() {
    let mut world = World::online("");
    world.say("", "/join #secret");
    world.server(":irc.example.org 473 ada #secret :Cannot join channel (+i)");
    assert_eq!(world.rows("").last().unwrap(), "#secret: Cannot join channel (+i)");
}

#[test]
fn people_who_come_and_go_share_a_row() {
    let mut world = World::online("extended-join chghost");
    world.join("#rust");
    world.server(
        ":dora!d@d JOIN #rust dora :Dora
         :emil!e@e JOIN #rust * :Emil
         :ben!b@b QUIT :Ping timeout
         :cara!c@c PART #rust :bye
         :emil!e@e NICK finn",
    );
    assert_eq!(world.rows("#rust"), ["dora and finn joined, ben and cara left"]);
    assert_eq!(members(&world, "#rust"), ["ada", "dora", "finn"]);
    assert_eq!(world.chat("#rust").history.unread(), 0);
    world.server(":dora!d@d PRIVMSG #rust :hi\n:dora!d@d PART #rust");
    let expected = ["dora and finn joined, ben and cara left", "dora: hi", "dora left"];
    assert_eq!(world.rows("#rust"), expected);
}

#[test]
fn a_person_in_a_conversation_who_changes_the_nick_keeps_it() {
    let mut world = World::online("");
    world.join("#rust");
    world.server(":ben!b@b PRIVMSG ada :a\n:ben!b@b NICK benno\n:benno!b@b PRIVMSG ada :b");
    assert_eq!(world.rows("benno"), ["ben: a", "ben is now benno", "benno: b"]);
    assert!(!world.has_chat("ben"));
    world.server(
        ":cara!c@c PRIVMSG ada :x
         :cara!c@c NICK benno",
    );
    assert_eq!(world.rows("cara"), ["cara: x"], "two conversations stay separate");
}

#[test]
fn topics_modes_and_removals_are_rows() {
    let mut world = World::online("");
    world.join("#rust");
    world.server(
        ":ben!b@b TOPIC #rust :New \u{2}one
         :ben!b@b MODE #rust +o-v+l cara cara 9
         :ben!b@b MODE #rust +v cara
         :ben!b@b KICK #rust cara :spam
         :ben!b@b TOPIC #rust :",
    );
    let expected = [
        "ben changed the topic to: New one",
        "ben set the mode +o-v+l cara cara 9",
        "ben removed cara: spam",
        "ben removed the topic",
    ];
    assert_eq!(world.rows("#rust"), expected);
    assert_eq!(members(&world, "#rust"), ["ada", "@ben"]);
    assert_eq!(world.client.news(), 0);
    world.server(":ben!b@b KICK #rust ada :ada");
    assert_eq!(world.rows("#rust").last().unwrap(), "ben removed you");
    assert!(!world.chat("#rust").is_joined);
    assert_eq!(world.client.news(), 1);
}

#[test]
fn an_invitation_needs_attention() {
    let mut world = World::online("");
    world.server(":ben!b@b INVITE ada #secret");
    assert_eq!(world.rows("").last().unwrap(), "ben invites you to #secret");
    assert_eq!(world.client.news(), 1);
}

#[test]
fn people_can_be_away() {
    let mut world = World::online("away-notify");
    world.join("#rust");
    world.say("", "/query ben");
    world.server(":ben!b@b AWAY :Lunch");
    assert!(world.chat("#rust").members().any(|member| member.nick == "ben" && member.is_away));
    world.server(":irc.example.org 301 ada ben :Lunch");
    assert_eq!(world.rows("ben"), ["ben is away: Lunch"]);
    world.server(":ben!b@b AWAY");
    assert!(world.chat("#rust").members().all(|member| !member.is_away));
}

#[test]
fn the_channels_are_joined_again_after_the_connection_was_lost() {
    let mut world = World::online("");
    world.join("#rust");
    world.say("", "/join #secret cat");
    world.server(":ada!a@b JOIN #secret\n:ben!b@b PRIVMSG #rust :hi");
    assert_eq!(world.client.settings()[0].channels, ["#rust", "#secret"]);
    assert!(world.outputs.contains(&Output::SaveSettings));
    world.lose();
    assert!(!world.chat("#rust").is_joined);
    world.wait(4 * SECOND);
    world.sent();
    world.register("", "");
    let joins: Vec<_> = world.sent().into_iter().filter(|line| line.starts_with("JOIN")).collect();
    assert_eq!(joins, ["JOIN #secret cat", "JOIN #rust"]);
    world.server(":ada!a@b JOIN #rust");
    let gap = "You were not in the channel. Messages can be missing here.";
    assert_eq!(world.rows("#rust"), ["ben: hi", gap]);
    world.say("#rust", "/part");
    world.server(":ada!a@b PART #rust");
    assert_eq!(world.client.settings()[0].channels, ["#secret"]);
}

#[test]
fn many_channels_need_several_lines() {
    let channels: Vec<_> = (0..60).map(|number| format!("#channel-{number:02}")).collect();
    let mut settings = settings();
    settings.channels.clone_from(&channels);
    let mut world = World::new(settings);
    world.register("", "");
    let lines: Vec<_> = world.sent().into_iter().filter(|line| line.starts_with("JOIN")).collect();
    assert!(lines.len() > 1 && lines.iter().all(|line| line.len() < 500));
    let names: Vec<_> = lines.iter().flat_map(|line| line["JOIN ".len()..].split(',')).collect();
    assert_eq!(names, channels);
}

#[test]
fn a_chat_is_left_and_then_removed() {
    let mut world = World::online("");
    world.join("#rust");
    let id = world.id("#rust");
    world.client.leave(id, world.now).unwrap();
    world.run();
    assert_eq!(world.sent(), ["PART #rust"]);
    world.server(":ada!a@b PART #rust");
    world.client.leave(id, world.now).unwrap();
    world.run();
    assert!(!world.has_chat("#rust") && world.changes().contains(&Change::Gone(id)));
    assert!(world.client.leave(world.id(""), world.now).is_err());
}

#[test]
fn a_message_for_the_operators_is_in_the_channel() {
    let mut world = World::new(settings());
    world.register("", "STATUSMSG=@+ CASEMAPPING=ascii");
    world.join("#rust");
    world.server(":ben!b@b PRIVMSG @#rust :only for some");
    assert_eq!(world.rows("#rust"), ["ben: only for some"]);
}

#[test]
fn names_with_hidden_characters_are_shown_without_them() {
    let mut world = World::online("");
    world.server(":be\u{200b}n!b@b PRIVMSG ada :a");
    assert_eq!(world.rows("be\u{200b}n"), ["ben: a"]);
}
