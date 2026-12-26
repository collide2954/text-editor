//! Tests of the list and of the settings.

use text_editor_interface::{Problem, Security, ToPlugin};
use text_editor_window::{Row, Tone};

use crate::irc::{Irc, NETWORK, NOW};

const TLS: Security = Security::Tls { trusted: None };

#[test]
fn the_first_network_is_set_up_with_prompts() {
    let mut irc = Irc::new("");
    irc.press("M-x i r c RET");
    assert_eq!(irc.lines(), ["There are no networks.", "The key a adds one."]);
    let answers = [
        ("Name of the network: ", "Bouncer"),
        ("Server, as host or host:port: ", "a b"),
        ("This is not a server. Server, as host or host:port: a b", ""),
    ];
    for (label, answer) in answers {
        assert_eq!(irc.bottom(), label);
        irc.write(answer);
        irc.press("RET");
    }
    irc.press("C-a C-k");
    irc.write("bnc.example.org:7000");
    irc.press("RET");
    assert_eq!(irc.bottom(), "Encrypt the connection with TLS? (y/n) ");
    irc.press("y");
    irc.write("ada");
    irc.press("RET");
    irc.write("ada");
    irc.press("RET");
    irc.write("top secret");
    assert_eq!(irc.bottom(), "Password: **********");
    irc.press("RET");
    let [connection] = &*irc.open else { panic!("{:?}", irc.open) };
    assert_eq!((&*connection.address, connection.security), ("bnc.example.org:7000", TLS));
    assert_eq!(irc.lines(), ["       Bouncer    connecting"]);
    assert_eq!(irc.mode(), "U:%%-  *irc*  All  (IRC, connecting)");
    irc.server(
        ":bnc.example.org CAP * LS :sasl=PLAIN
         :bnc.example.org CAP * ACK :sasl
         AUTHENTICATE +",
    );
    assert_eq!(irc.sent().last().unwrap(), "AUTHENTICATE AGFkYQB0b3Agc2VjcmV0");

    let wanted = "\
[[network]]
name = \"Bouncer\"
host = \"bnc.example.org\"
port = 7000
nick = \"ada\"
login = \"ada\"
password = true
";
    assert_eq!(irc.files["networks.toml"], wanted);
    assert_eq!(irc.keyring["ada@bnc.example.org"], "top secret");
    let lines = irc.lines();
    let all = format!("{:?} {:?} {lines:?}", irc.said, irc.plugin);
    assert!(!all.contains("top secret") && !all.contains("AGFkYQB0b3Agc2VjcmV0"));
}

fn tones(row: &Row) -> Vec<Tone> {
    row.pieces.iter().map(|piece| piece.tone).collect()
}

#[test]
fn the_list_has_the_new_and_the_last_messages() {
    let mut irc = Irc::with_channel("");
    irc.hear("ben", "#rust", "\u{2}hello\u{2} all");
    irc.hear("cara", "ada", "Are you there?");
    irc.server(":ben!b@b.example PRIVMSG #rust :\u{1}ACTION waves\u{1}");
    let wanted = [
        "       Example         ada",
        "    2    #rust  14:02  ben waves",
        "    1    cara   14:02  Are you there?",
    ];
    assert_eq!(irc.lines(), wanted);
    let rows = irc.rows();
    let quiet = [Tone::Quiet, Tone::Plain, Tone::Quiet, Tone::Quiet];
    assert_eq!(tones(&rows[1]), quiet, "the messages of a channel stay in the background");
    assert_eq!(tones(&rows[2])[0], Tone::New);
    assert_eq!(irc.mode(), "U:%%-  *irc*  All  (IRC)  IRC:1");
    irc.hear("ben", "#rust", "ada: ping");
    assert_eq!(tones(&irc.rows()[1])[0], Tone::New);
    assert!(irc.mode().ends_with("IRC:2"));

    // After midnight, the times are dates.
    irc.wait(10 * 60 * 60);
    assert_eq!(irc.lines()[1], "    3    #rust  25 Dec  ben: ada: ping");
    irc.resize(14, 20);
    assert_eq!(irc.lines()[1], "    3    #rust  25 \u{2026}");
}

#[test]
fn the_list_explains_its_keys() {
    let mut irc = Irc::online("");
    let lines: Vec<_> = irc.draw().iter().map(crate::session::line).collect();
    let wanted = [
        "  RET  open                    D    remove a network",
        "  j    join a channel          c    connect or disconnect",
        "  k    leave a channel         t    trust a certificate",
        "  a    add a network           q    close this list",
        "  e    edit a network",
        "",
        "       Example    ada",
    ];
    assert_eq!(lines, wanted);
    irc.press("k");
    assert_eq!(irc.message(), "This works only in a channel", "the cursor is on the network");
}

#[test]
fn the_keys_of_the_list_change_a_network() {
    let mut irc = Irc::with_channel("");
    irc.press("n k");
    assert_eq!(irc.sent(), ["PART #rust"]);
    irc.server(":ada!a@ada.example PART #rust");
    irc.press("k");
    assert_eq!(irc.lines(), ["       Example    ada"]);
    irc.press("k");
    assert_eq!(irc.message(), "This works only in a channel");
    irc.press("j b e n RET");
    assert_eq!(irc.name(), "ben");
    irc.press("C-x b * i r c * RET");

    irc.press("c");
    assert_eq!(irc.open.len(), 0);
    assert_eq!(irc.lines()[0], "       Example    not connected");
    assert_eq!(irc.mode(), "U:%%-  *irc*  All  (IRC, offline)");
    irc.press("j");
    assert_eq!(irc.message(), "The network is not connected");
    irc.press("c");
    irc.register("");
    assert_eq!(irc.lines()[0], "       Example    ada");

    irc.press("e");
    assert_eq!(irc.bottom(), "Name of the network: Example");
    irc.press("C-a C-k");
    irc.write("Other");
    irc.press("RET RET n RET RET RET");
    assert_eq!(irc.open[0].address, "irc.example.org:6667");
    assert_eq!(irc.open[0].security, Security::Plain);
    let text = &irc.files["networks.toml"];
    assert!(text.starts_with("[[network]]\nname = \"Other\"") && text.contains("tls = false"));

    irc.press("D");
    assert_eq!(irc.bottom(), "Remove Other with its password and its messages? (y/n) ");
    irc.press("n D y");
    assert_eq!((irc.open.len(), irc.files["networks.toml"].as_str()), (0, ""));
    assert_eq!(irc.lines()[0], "There are no networks.");
    irc.press("RET");
    assert_eq!(irc.message(), "There is no network on this line");
}

#[test]
fn the_user_decides_about_a_certificate() {
    let mut irc = Irc::new(NETWORK);
    let reason = "The certificate has expired".into();
    irc.refusal = Some(Problem::Untrusted { certificate: [0xab; 32], reason });
    irc.press("M-x i r c RET");
    let half = ["ab"; 16].join(":");
    let wanted = [
        "       Example    The certificate has expired".into(),
        format!("       SHA-256 {half}:"),
        format!("               {half}"),
    ];
    assert_eq!(irc.lines(), wanted);
    irc.press("n t");
    assert_eq!(irc.bottom(), "Trust the certificate with this fingerprint? (y/n) ");
    irc.press("n");
    assert!(!irc.files["networks.toml"].contains("certificate"));
    irc.refusal = None;
    irc.press("t y");
    assert_eq!(irc.open[0].security, Security::Tls { trusted: Some([0xab; 32]) });
    let text = &irc.files["networks.toml"];
    assert!(text.starts_with("# The network of the tests.\n[[network]]"));
    assert!(text.contains(&format!("certificate = \"{half}:{half}\"")));
    irc.press("n t");
    assert_eq!(irc.message(), "There is no certificate that needs your decision");
}

#[test]
fn a_lost_connection_returns() {
    let mut irc = Irc::with_channel("");
    irc.refusal = Some(Problem::Failed("The server refused the connection".into()));
    irc.lose(None);
    let line = "       Example    The server closed the connection, next attempt 14:02";
    assert_eq!(irc.lines()[0], line);
    irc.wait(20);
    assert!(irc.lines()[0].contains("The server refused the connection"));
    irc.refusal = None;
    irc.press("c");
    irc.register("");
    assert_eq!(irc.lines()[0], "       Example    ada");
}

#[test]
fn the_networks_of_a_bouncer_follow_it() {
    let mut irc = Irc::online("batch soju.im/bouncer-networks");
    let bouncer = irc.open[0].id;
    irc.server(
        ":irc.example.org BOUNCER NETWORK 1 name=Libera;state=connected
         :irc.example.org BOUNCER NETWORK 2 name=OFTC;state=disconnected;error=No\\sroute",
    );
    assert_eq!(irc.open.len(), 3);
    for index in [2, 1] {
        irc.open.swap(index, 2);
        irc.register("batch soju.im/bouncer-networks");
    }
    let id = irc.open[2].id;
    irc.server_of(id, ":ada!a@ada.example JOIN #rust");
    let lines = irc.lines();
    let wanted =
        ["       Example", "         Libera", "           #rust", "         OFTC       No route"];
    for (line, wanted) in lines.iter().zip(wanted) {
        assert!(line.starts_with(wanted), "{lines:?}");
    }
    irc.press("n e");
    assert_eq!(irc.message(), "The bouncer Example has the settings of Libera");
    irc.press("c");
    assert_eq!(irc.open.len(), 0, "all of them are closed");
    assert_ne!(bouncer, id);
}

#[test]
fn a_wrong_file_stays_as_it_is() {
    let wrong = format!("{NETWORK}port = \"many\"\n");
    let mut irc = Irc::new(&wrong);
    irc.press("M-x i r c RET");
    let lines = irc.lines();
    assert!(lines[0].starts_with("networks.toml, line 6: "), "{lines:?}");
    assert_eq!(lines.last().unwrap(), "M-x irc reads it again");
    irc.press("a");
    assert!(irc.message().starts_with("networks.toml, line 6: "));
    assert_eq!(irc.files["networks.toml"], wrong);
    irc.files.insert("networks.toml".into(), NETWORK.into());
    irc.press("M-x i r c RET");
    assert_eq!(irc.lines(), ["       Example    connecting"]);

    // The user edits the file while the plugin runs.
    irc.files.insert("networks.toml".into(), format!("{NETWORK}# My comment\n"));
    irc.press("D y");
    assert!(irc.message().starts_with("The networks are not saved: another program has changed"));
    assert!(irc.files["networks.toml"].ends_with("# My comment\n"));
}

#[test]
fn a_missing_password_can_be_entered_again() {
    let mut irc = Irc::new(&format!("{NETWORK}login = \"ada\"\npassword = true\n"));
    irc.press("M-x i r c RET");
    assert_eq!(irc.open.len(), 0);
    assert!(irc.lines()[0].contains("The password of this network is not in the keyring"));
    irc.press("e RET RET y RET RET c a t RET");
    assert_eq!((irc.open.len(), &*irc.keyring["ada@irc.example.org"]), (1, "cat"));
}

#[test]
fn the_connections_stay_without_a_window() {
    let mut irc = Irc::with_channel("");
    irc.press("RET");
    irc.write("half a message");
    irc.plugin.hear(ToPlugin::Detached);
    irc.hear("cara", "ada", "Are you there?");
    assert!(!irc.plugin.is_over());
    irc.wait(24 * 60 * 60);
    irc.server("PONG irc.example.org");
    let positions = irc.files.get("positions.toml").cloned();
    irc.plugin.hear(ToPlugin::Attached { zone: "America/Chicago".into(), width: 70 });
    irc.press("M-x i r c RET");
    assert_eq!(irc.lines()[2], "    1    cara   25 Dec  Are you there?");
    assert!(irc.mode().ends_with("IRC:1"));
    assert_eq!(positions, None, "nothing was read");

    irc.press("M-x i r c - d i s c o n n e c t RET");
    assert!(irc.plugin.is_over() && irc.open.is_empty());
    assert!(irc.now.get() > NOW);
}

#[test]
fn a_plugin_without_a_connection_ends_with_its_window() {
    let mut irc = Irc::online("");
    irc.press("c");
    assert!(!irc.plugin.is_over());
    irc.plugin.hear(ToPlugin::Detached);
    assert!(irc.plugin.is_over());
}
