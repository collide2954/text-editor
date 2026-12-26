//! The networks in the text of their file. The caller reads and writes the file itself.

use serde::Deserialize;
use toml_edit::{ArrayOfTables, DocumentMut, Item, Table, Value};

use crate::settings::Settings;

const FILE: &str = "networks.toml";
/// The names of all settings of a network.
const NAMES: [&str; 10] = [
    "name",
    "host",
    "port",
    "tls",
    "certificate",
    "nick",
    "real_name",
    "login",
    "password",
    "channels",
];

#[derive(Default, Deserialize)]
struct File {
    #[serde(default)]
    network: Vec<Settings>,
}

/// Reads the networks, which are the tables `[[network]]`.
///
/// # Errors
///
/// Returns a message for the user if the text is not valid. It contains no value of a setting.
pub fn read_networks(text: &str) -> Result<Vec<Settings>, String> {
    let file: File = toml_edit::de::from_str(text).map_err(|error| {
        let start = error.span().map_or(0, |span| span.start.min(text.len()));
        let line = text.get(..start).map_or(1, |before| before.split('\n').count());
        format!("{FILE}, line {line}: {}", error.message())
    })?;
    let networks = file.network;
    for (index, network) in networks.iter().enumerate() {
        if networks[..index].iter().any(|other| other.name == network.name) {
            return Err(format!("{FILE}: two networks have the name {}", network.name));
        }
    }
    Ok(networks)
}

/// Returns the text with these networks. Comments and all other settings stay.
///
/// # Errors
///
/// Returns a message for the user if the text is not valid, or if its networks have a form that
/// this function cannot change.
pub fn write_networks(text: &str, networks: &[Settings]) -> Result<String, String> {
    let old = read_networks(text)?;
    let explain = |error: &dyn std::fmt::Display| format!("{FILE} cannot be changed: {error}");
    let form = || format!("{FILE}: each network must be a table [[network]]");
    let mut document: DocumentMut = text.parse().map_err(|_| form())?;
    let tables =
        document.entry("network").or_insert_with(|| Item::ArrayOfTables(ArrayOfTables::new()));
    let tables = tables.as_array_of_tables_mut().ok_or_else(form)?;
    let name = |table: &Table| table.get("name").and_then(Item::as_str).map(str::to_owned);
    tables.retain(|table| networks.iter().any(|own| name(table).as_ref() == Some(&own.name)));
    for network in networks {
        if old.contains(network) {
            continue;
        }
        let new = toml_edit::ser::to_document(network).map_err(|error| explain(&error))?;
        let place = tables.iter().position(|table| name(table).as_ref() == Some(&network.name));
        match place.and_then(|place| tables.get_mut(place)) {
            Some(table) => change(table, new.as_table()),
            None => tables.push(new.as_table().clone()),
        }
    }
    let text = document.to_string();
    let written = read_networks(&text)?;
    let is_complete =
        written.len() == networks.len() && networks.iter().all(|own| written.contains(own));
    if is_complete { Ok(text) } else { Err(form()) }
}

/// Changes the settings of a network that are different, and keeps their comments.
fn change(table: &mut Table, new: &Table) {
    for name in NAMES {
        let Some(value) = new.get(name).and_then(Item::as_value) else {
            table.remove(name);
            continue;
        };
        match table.get_mut(name).and_then(Item::as_value_mut) {
            Some(old) if is_same(old, value) => {}
            Some(old) => {
                let mut value = value.clone();
                *value.decor_mut() = old.decor().clone();
                *old = value;
            }
            None => drop(table.insert(name, Item::Value(value.clone()))),
        }
    }
}

fn is_same(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::Array(left), Value::Array(right)) => {
            left.len() == right.len()
                && left.iter().zip(right.iter()).all(|(left, right)| is_same(left, right))
        }
        _ => {
            left.as_str() == right.as_str()
                && left.as_integer() == right.as_integer()
                && left.as_bool() == right.as_bool()
        }
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::settings::Fingerprint;

    const TEXT: &str = "\
# My settings
theme = 'adwaita'

[[network]] # the bouncer
name = 'Home'
host = \"irc.example.org\" # in the cellar
nick = 'ada'
tls = true
channels = [
    '#rust', # daily
]
color = 'gray'

# Not often.
[[network]]
name = 'Work'
host = 'work.example.org'
nick = 'ada'

[keys]
quit = 'q'
";

    #[test]
    fn only_the_changed_lines_are_different() {
        let mut networks = read_networks(TEXT).unwrap();
        assert_eq!(networks.len(), 2);
        assert_eq!(networks[0].channels, ["#rust"]);
        assert_eq!(write_networks(TEXT, &networks), Ok(TEXT.into()));
        networks[0].host = "irc2.example.org".into();
        networks[0].port = Some(7000);
        let text = write_networks(TEXT, &networks).unwrap();
        let expected = TEXT
            .replace("\"irc.example.org\" #", "\"irc2.example.org\" #")
            .replace("tls = true\n", "")
            .replace("color = 'gray'\n", "color = 'gray'\nport = 7000\n");
        assert_eq!(text, expected);
        networks.remove(0);
        let text = write_networks(&text, &networks).unwrap();
        assert!(text.starts_with("# My settings\ntheme = 'adwaita'\n"), "{text}");
        assert!(!text.contains("Home") && text.contains("# Not often.\n[[network]]"));
        assert!(text.ends_with("\n[keys]\nquit = 'q'\n"));
    }

    #[test]
    fn the_first_network_and_no_network() {
        let network = Settings::new("Home", "irc.example.org", "ada");
        let text = write_networks("", std::slice::from_ref(&network)).unwrap();
        let expected = "[[network]]\nname = \"Home\"\nhost = \"irc.example.org\"\nnick = \"ada\"\n";
        assert_eq!(text, expected);
        assert_eq!(write_networks(&text, &[]), Ok(String::new()));
        let text = write_networks("theme = 'a'\n\n[other]\nkey = 1\n", &[network]).unwrap();
        assert!(text.starts_with("theme = 'a'\n\n[other]\nkey = 1\n"), "{text}");
        assert_eq!(read_networks("theme = 'a'"), Ok(vec![]));
    }

    #[test]
    fn a_mistake_is_told_with_its_line_and_without_a_password() {
        let wrong = TEXT.replace("quit = 'q'", "quit = ");
        assert!(read_networks(&wrong).unwrap_err().starts_with("networks.toml, line 21: "));
        assert!(write_networks(&wrong, &[]).is_err());
        for password in ["'cat'", "1234", "12.5", "['cat']", "{ text = 'cat' }"] {
            let wrong = TEXT.replace("color = 'gray'", &format!("password = {password}"));
            let error = read_networks(&wrong).unwrap_err();
            assert!(error.contains("line 12: `password` is only true or false"), "{error}");
            assert!(!["cat", "1234", "12.5"].iter().any(|part| error.contains(part)), "{error}");
        }
        for password in ["cat", "'cat", "cat-1!"] {
            let wrong = TEXT.replace("color = 'gray'", &format!("password = {password}"));
            let error = read_networks(&wrong).unwrap_err();
            assert!(error.contains("line 12") && !error.contains("cat"), "{error}");
        }
        let error = read_networks(&TEXT.replace("'Work'", "'Home'")).unwrap_err();
        assert_eq!(error, "networks.toml: two networks have the name Home");
    }

    #[test]
    fn networks_in_another_form_are_not_changed() {
        let text = "network = [{ name = 'Home', host = 'a', nick = 'b' }]\n";
        let networks = read_networks(text).unwrap();
        assert_eq!(networks.len(), 1);
        assert!(write_networks(text, &[]).unwrap_err().contains("[[network]]"));
    }

    fn settings() -> impl Strategy<Value = Settings> {
        let word = || any::<String>();
        let first = (word(), word(), word(), any::<Option<u16>>(), any::<bool>(), any::<bool>());
        let second = (any::<Option<[u8; 32]>>(), any::<Option<String>>(), any::<Option<String>>());
        (first, second, proptest::collection::vec(word(), 0..3)).prop_map(
            |((name, host, nick, port, tls, has_password), (digest, real, login), channels)| {
                Settings {
                    port,
                    tls,
                    has_password,
                    certificate: digest.map(Fingerprint),
                    real_name: real,
                    login,
                    channels,
                    ..Settings::new(&name, &host, &nick)
                }
            },
        )
    }

    proptest! {
        #[test]
        fn each_change_of_a_network_is_in_the_text(first in settings(), second in settings()) {
            let text = write_networks(TEXT, std::slice::from_ref(&first)).unwrap();
            prop_assert_eq!(read_networks(&text), Ok(vec![first.clone()]));
            let changed = Settings { name: first.name, ..second };
            let text = write_networks(&text, std::slice::from_ref(&changed)).unwrap();
            prop_assert_eq!(read_networks(&text), Ok(vec![changed]));
            prop_assert!(text.contains("theme = 'adwaita'") && text.contains("quit = 'q'"));
        }
    }

    #[test]
    fn the_names_are_complete() {
        let settings = Settings {
            port: Some(1),
            tls: false,
            certificate: Some(Fingerprint([1; 32])),
            real_name: Some("Ada".into()),
            login: Some("ada".into()),
            has_password: true,
            channels: vec!["#rust".into()],
            ..Settings::new("Home", "a", "b")
        };
        let document = toml_edit::ser::to_document(&settings).unwrap();
        assert_eq!(document.iter().map(|(name, _)| name).collect::<Vec<_>>(), NAMES);
    }
}
