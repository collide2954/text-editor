//! Tests of the channels and the conversations.

use text_editor_window::Tone;

use crate::irc::Irc;

/// Opens `#rust` from the list.
fn in_channel(caps: &str) -> Irc {
    let mut irc = Irc::with_channel(caps);
    irc.press("n RET");
    assert_eq!(irc.name(), "#rust");
    irc
}

#[test]
fn a_channel_has_its_messages_in_columns() {
    let mut irc = Irc::with_channel("");
    irc.hear("ben", "#rust", "hello\u{202e} all");
    irc.hear("ben", "#rust", "A long message has more than one row here, and it ends at a word");
    irc.server(
        ":cara!c@cara.example JOIN #rust
         :dan!d@dan.example JOIN #rust
         :dan!d@dan.example QUIT :Bye",
    );
    irc.hear("ben", "#rust", "ada: ping");
    irc.server(":ben!b@b.example PRIVMSG #rust :\u{1}ACTION waves\u{1}");
    irc.server(":helper!h@h.example NOTICE #rust :3 new issues");
    irc.press("n RET");
    let wanted = [
        "Friday, 25 December 2026",
        "New messages",
        "14:02  ben       hello all",
        "14:02            A long message has more than one row here, and it",
        "                 ends at a word",
        "14:02            cara joined, dan joined and left",
        "14:02  ben       ada: ping",
        "14:02            * waves",
        "14:02  -helper-  3 new issues",
        "> ",
    ];
    assert_eq!(irc.lines(), wanted);
    assert_eq!(irc.draw()[6].pieces[1].tone, Tone::New, "the user is mentioned");
    assert_eq!(irc.mode(), "U:---  #rust  All  (Example, 3 people: The Rust language)");
    irc.press("C-x b * i r c * RET");
    assert!(irc.lines()[1].starts_with("         #rust"), "all messages are read");
}

#[test]
fn a_message_is_read_only_in_the_window() {
    let mut irc = in_channel("");
    irc.session.editor.set_focus(false);
    irc.hear("ben", "#rust", "ada: one");
    irc.hear("ben", "#rust", "two");
    assert!(irc.mode().ends_with("IRC:1"));
    let lines = irc.lines();
    assert_eq!(lines.iter().filter(|line| *line == "New messages").count(), 1);
    irc.session.editor.set_focus(true);
    irc.draw();
    assert!(!irc.mode().ends_with("IRC:1"));
    irc.hear("ben", "#rust", "three");
    assert_eq!(
        irc.lines(),
        [&lines[..lines.len() - 1], &["14:02       three".into(), "> ".into()]].concat()
    );
}

#[test]
fn a_message_is_quiet_until_the_server_has_it() {
    let mut irc = in_channel("");
    irc.writes = false;
    irc.write("hello");
    irc.press("RET");
    assert_eq!(irc.sent(), ["PRIVMSG #rust hello"]);
    let lines = irc.lines();
    assert_eq!(lines[lines.len() - 2..], ["...    ada  hello", "> "]);
    irc.press("C-x k RET");
    assert_eq!(irc.bottom(), "#rust has unfinished work. Discard it (d) or cancel (n)? ");
    irc.press("n");
    irc.write_all();
    let lines = irc.lines();
    assert_eq!(lines[lines.len() - 2..], ["14:02  ada  hello", "> "]);
    irc.press("RET");
    assert_eq!(irc.message(), "The message is empty");
}

#[test]
fn an_unsent_message_returns_to_the_input() {
    let mut irc = in_channel("");
    irc.writes = false;
    for text in ["one", "/msg ben two", "//three"] {
        irc.write(text);
        irc.press("RET");
    }
    irc.write("four");
    irc.lose(Some("The connection was reset"));
    assert!(irc.message().starts_with("The connection was lost"), "{}", irc.message());
    let lines = irc.lines();
    let input = &lines[lines.len() - 4..];
    assert_eq!(input, ["> one", "  /msg ben two", "  //three", "  four"]);
    irc.press("RET");
    assert_eq!(irc.message(), "The network is not connected");
}

/// Without a window, the plugin keeps the message until the next one.
#[test]
fn a_message_that_fails_without_a_window_waits_for_the_next_one() {
    let mut irc = in_channel("");
    irc.writes = false;
    irc.write("one");
    irc.press("RET");
    irc.plugin.hear(text_editor_interface::ToPlugin::Detached);
    irc.lose(Some("The connection was reset"));
    assert!(!irc.plugin.is_over());
    let zone = "UTC".into();
    irc.plugin.hear(text_editor_interface::ToPlugin::Attached { zone, width: 70 });
    irc.draw();
    irc.press("C-x b # r u s t RET");
    assert_eq!(irc.lines().last().unwrap(), "> one");
}

#[test]
fn a_password_for_a_service_is_not_shown() {
    let mut irc = Irc::online("");
    irc.press("j N i c k S e r v RET");
    irc.writes = false;
    irc.write("identify cat");
    irc.press("RET");
    assert_eq!(irc.sent(), ["PRIVMSG NickServ :identify cat"]);
    let (waiting, lines) = (irc.lines(), {
        irc.write_all();
        irc.lines()
    });
    for lines in [waiting, lines] {
        assert!(lines.iter().any(|line| line.ends_with("identify (hidden)")), "{lines:?}");
        assert!(!lines.iter().any(|line| line.contains("cat")));
    }
}

#[test]
fn tab_completes_nicks_channels_and_commands() {
    let mut irc = in_channel("");
    irc.server(":bella!b@b.example JOIN #rust");
    irc.write("c");
    irc.press("TAB");
    assert_eq!(irc.lines().last().unwrap(), "> cara: ");
    irc.write("ask B");
    irc.press("TAB");
    assert_eq!(irc.lines().last().unwrap(), "> cara: ask be");
    assert_eq!(irc.message(), "bella  ben");
    irc.write("n");
    irc.press("TAB");
    irc.write("in #r");
    irc.press("TAB");
    assert_eq!(irc.lines().last().unwrap(), "> cara: ask ben in #rust ");
    irc.write("x");
    irc.press("TAB");
    assert_eq!(irc.message(), "There is no completion");
    irc.press("C-a C-k");
    irc.write("/top");
    irc.press("TAB");
    irc.write("New topic");
    irc.press("RET");
    assert_eq!(irc.sent(), ["TOPIC #rust :New topic"]);
    assert_eq!(irc.lines().last().unwrap(), "> ");
    irc.write("/dance");
    irc.press("RET");
    assert_eq!(
        irc.message(),
        "There is no command /dance. Start the message with // to send a slash"
    );
}

#[test]
fn older_messages_are_loaded_at_the_top() {
    let mut irc = in_channel("batch draft/chathistory message-tags server-time");
    irc.sent();
    let messages = |from: usize, to: usize| {
        let mut lines = vec!["BATCH +a chathistory #rust".to_owned()];
        lines.extend((from..to).map(|number| {
            let time = format!("2026-12-25T1{}:{:02}:00.000Z", number / 60, number % 60);
            format!("@batch=a;time={time};msgid=m{number} :ben!b@b PRIVMSG #rust :number {number}")
        }));
        lines.push("BATCH -a".into());
        lines.join("\n")
    };
    irc.server(&messages(100, 200));
    irc.press("M-<");
    let asked = irc.sent();
    assert!(asked.iter().any(|line| line.starts_with("CHATHISTORY BEFORE #rust")), "{asked:?}");
    let top = irc.lines();
    irc.server(&messages(40, 100));
    let lines = irc.lines();
    assert_eq!(lines[3], top[3], "the visible messages stay");
    irc.press("M-<");
    assert!(irc.lines()[1].ends_with("number 40"), "{:?}", irc.lines());
}

#[test]
fn a_channel_of_two_networks_has_two_buffers() {
    let second = crate::irc::NETWORK.replace("Example", "Other");
    let mut irc = Irc::new(&format!("{}{second}", crate::irc::NETWORK));
    irc.press("M-x i r c RET");
    for _ in 0..2 {
        irc.register("");
        irc.joined("#rust");
        irc.open.rotate_right(1);
    }
    irc.press("n RET");
    assert_eq!(irc.name(), "#rust (Example)");
    irc.press("C-x b * i r c * RET n n RET");
    assert_eq!(irc.name(), "#rust (Other)");
    irc.server(":ada!a@ada.example PART #rust");
    irc.write("text");
    irc.press("RET");
    assert_eq!(irc.message(), "You are not in this channel. /join enters it");
}
