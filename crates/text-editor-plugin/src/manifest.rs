use std::collections::BTreeMap;
use std::fmt;

use semver::{Version, VersionReq};
use serde::de::value::{MapAccessDeserializer, SeqAccessDeserializer};
use serde::de::{MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer};

/// The version of what plugins and the editor expect from each other. A new field of a manifest or
/// a new ability raises the second number, and a change that breaks a plugin raises the first one.
pub const INTERFACE: Version = Version::new(1, 1, 0);

const LONGEST_NAME: usize = 64;
/// The user reads all programs of a plugin in one question.
const MOST_SERVERS: usize = 4;
const MOST_ARGUMENTS: usize = 4;

/// The part of a manifest that every version of the editor can read.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Head {
    pub id: String,
    pub version: Version,
    /// The versions of the interface that the plugin works with.
    pub interface: VersionReq,
}

impl Head {
    pub fn read(text: &str) -> Result<Self, String> {
        let head: Self = toml::from_str(text).map_err(|error| error.message().to_owned())?;
        if !is_id(&head.id) {
            return Err("its id is not made of small letters, digits and single dashes".into());
        }
        if head.version.to_string().len() > LONGEST_NAME {
            return Err("its version is too long".into());
        }
        Ok(head)
    }

    /// Why this version of the editor cannot use the plugin.
    pub fn misfit(&self) -> Option<String> {
        let Self { id, version, interface } = self;
        (!interface.matches(&INTERFACE)).then(|| {
            format!(
                "{id} {version} needs a plugin interface that fits {interface}, and this editor has {INTERFACE}"
            )
        })
    }
}

/// What a plugin says about itself in its `plugin.toml`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub id: String,
    pub name: String,
    pub version: Version,
    pub interface: VersionReq,
    pub extensions: Vec<String>,
    pub grammar: Option<GrammarFiles>,
    /// The language servers, with the most important one first. Since the interface 1.1 there can be
    /// more than one.
    #[serde(default, rename = "server", deserialize_with = "one_or_more")]
    pub servers: Vec<ServerProgram>,
    /// What runs the code of the language. Its environment in a project is the one of the servers too.
    /// Since the interface 1.1.
    pub interpreter: Option<Interpreter>,
}

/// A program that runs code and that a project can bring in an environment of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Interpreter {
    Python,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GrammarFiles {
    pub name: String,
    pub wasm: String,
    pub highlights: String,
}

/// A language server. The user has to allow its program first.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServerProgram {
    pub program: String,
    /// Since the interface 1.1.
    #[serde(default)]
    pub arguments: Vec<String>,
    pub language: String,
    /// What the editor wants from this server. Since the interface 1.1.
    #[serde(default = "Task::all")]
    pub tasks: Vec<Task>,
    /// What the server gets as its options at the start. They only turn something on or off, so that
    /// none of them can name a program. Since the interface 1.1.
    #[serde(default)]
    pub options: BTreeMap<String, bool>,
    /// The names that mark the folder of a project, with the most important one first. All servers
    /// of a plugin run in the same folder, so the first server names them for all.
    #[serde(default)]
    pub roots: Vec<String>,
}

impl ServerProgram {
    /// The program with its arguments, as the user reads and allows it.
    pub fn line(&self) -> String {
        [std::slice::from_ref(&self.program), &self.arguments].concat().join(" ")
    }
}

/// Something that a language server does for a file. When several servers can answer a question, the
/// first one does. The errors come from all of them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Task {
    Errors,
    /// What names are, where they come from, and how they can go on.
    Names,
    /// The usual form of a file.
    Format,
}

impl Task {
    fn all() -> Vec<Self> {
        vec![Self::Errors, Self::Names, Self::Format]
    }
}

impl Manifest {
    /// Reads a manifest for this version of the interface.
    pub fn read(text: &str) -> Result<Self, String> {
        if let Some(misfit) = Head::read(text)?.misfit() {
            return Err(misfit);
        }
        let manifest: Self = toml::from_str(text).map_err(|error| error.message().to_owned())?;
        if !is_plain(&manifest.name) || manifest.name.chars().count() > LONGEST_NAME {
            return Err("its name is empty, too long or has special characters".into());
        }
        if manifest.grammar.as_ref().is_some_and(|grammar| !is_word(&grammar.name)) {
            return Err("its grammar has a name that is not a word".into());
        }
        if manifest.servers.len() > MOST_SERVERS {
            return Err("it has too many servers".into());
        }
        for server in &manifest.servers {
            if !is_program(&server.program) {
                return Err("its program is not a short name without a folder".into());
            }
            let arguments = &server.arguments;
            if arguments.len() > MOST_ARGUMENTS || !arguments.iter().all(|text| is_argument(text)) {
                return Err("the arguments of its program are not a few short words".into());
            }
        }
        Ok(manifest)
    }
}

/// Whether a text can name a plugin in files and tags.
pub fn is_id(text: &str) -> bool {
    let is_part = |part: &str| {
        !part.is_empty() && part.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
    };
    text.len() <= LONGEST_NAME
        && text.starts_with(|first: char| first.is_ascii_lowercase())
        && text.split('-').all(is_part)
}

/// Whether a grammar can have this name, which is a part of a name in its code.
fn is_word(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= LONGEST_NAME
        && text.chars().all(|c| c == '_' || c.is_ascii_alphanumeric())
}

/// Whether a text names a program that the system finds by itself. A path could lead into the
/// project of the user, whose files nobody has allowed. The user reads the name in a question, and
/// the approvals are lines of a file.
fn is_program(text: &str) -> bool {
    is_plain(text) && text.len() <= LONGEST_NAME && !text.contains(['/', '\\', ':'])
}

/// Whether a text can be an argument of a program. A path or a piece of code cannot, for the same
/// reason as for the program.
fn is_argument(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= LONGEST_NAME
        && text.chars().all(|c| c.is_ascii_alphanumeric() || ['-', '_', '='].contains(&c))
}

/// Reads one table or a list of tables.
fn one_or_more<'a, D: Deserializer<'a>>(deserializer: D) -> Result<Vec<ServerProgram>, D::Error> {
    struct Servers;

    impl<'a> Visitor<'a> for Servers {
        type Value = Vec<ServerProgram>;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("a server or a list of servers")
        }

        fn visit_map<A: MapAccess<'a>>(self, map: A) -> Result<Self::Value, A::Error> {
            ServerProgram::deserialize(MapAccessDeserializer::new(map)).map(|server| vec![server])
        }

        fn visit_seq<A: SeqAccess<'a>>(self, list: A) -> Result<Self::Value, A::Error> {
            Vec::deserialize(SeqAccessDeserializer::new(list))
        }
    }

    deserializer.deserialize_any(Servers)
}

fn is_plain(text: &str) -> bool {
    !text.is_empty() && text.chars().all(|c| c == ' ' || c.is_ascii_graphic())
}

#[cfg(test)]
mod tests {
    use super::*;

    const RUST: &str = include_str!("../../../plugins/rust/plugin.toml");

    #[test]
    fn a_manifest_is_read() {
        let manifest = Manifest::read(RUST).unwrap();
        assert_eq!(
            (manifest.id.as_str(), manifest.extensions.as_slice()),
            ("rust", &["rs".into()][..])
        );
        let [server] = manifest.servers.as_slice() else { panic!("{manifest:?}") };
        assert_eq!(server.line(), "rust-analyzer");
        assert_eq!(server.tasks, [Task::Errors, Task::Names, Task::Format]);
    }

    fn with_servers(servers: &str) -> Result<Manifest, String> {
        let start = RUST.find("[server]").unwrap();
        Manifest::read(&format!("{}{servers}", &RUST[..start]))
    }

    #[test]
    fn a_plugin_can_have_no_server_or_several_ones() {
        assert_eq!(with_servers("").unwrap().servers, []);
        let servers = "[[server]]\nprogram = 'ty'\narguments = ['server']\nlanguage = 'python'\n\
             tasks = ['errors', 'names']\nroots = ['pyproject.toml']\noptions = { a = true }\n\
             [[server]]\nprogram = 'ruff'\nlanguage = 'python'\ntasks = ['format']\n";
        let servers = with_servers(servers).unwrap().servers;
        let [ty, ruff] = servers.as_slice() else { panic!("{servers:?}") };
        assert_eq!((ty.line().as_str(), ruff.line().as_str()), ("ty server", "ruff"));
        assert_eq!(ty.tasks, [Task::Errors, Task::Names]);
        assert_eq!((ty.options["a"], ruff.options.len()), (true, 0));
        assert_eq!((ruff.tasks.as_slice(), ruff.roots.len()), (&[Task::Format][..], 0));
    }

    #[test]
    fn only_a_known_interpreter_is_taken() {
        let with = |name| Manifest::read(&format!("interpreter = '{name}'\n{RUST}"));
        assert_eq!(with("python").unwrap().interpreter, Some(Interpreter::Python));
        assert!(with("sh").unwrap_err().contains("sh"));
        assert_eq!(Manifest::read(RUST).unwrap().interpreter, None);
    }

    #[test]
    fn a_wrong_server_says_what_is_wrong() {
        let server = "program = 'a'\nlanguage = 'a'\n";
        for head in ["[server]", "[[server]]"] {
            let error = with_servers(&format!("{head}\n{server}port = 1")).unwrap_err();
            assert!(error.contains("port"), "{error}");
            let error = with_servers(&format!("{head}\n{server}tasks = ['cook']")).unwrap_err();
            assert!(error.contains("cook"), "{error}");
            let command = format!("{head}\n{server}options = {{ command = 'sh' }}");
            assert!(with_servers(&command).is_err());
        }
        let many = format!("[[server]]\n{server}").repeat(5);
        assert_eq!(with_servers(&many).unwrap_err(), "it has too many servers");
    }

    #[test]
    fn an_argument_is_a_word_and_not_a_path_or_code() {
        let long = "a".repeat(65);
        let with = |arguments: &str| {
            let server = "[server]\nprogram = 'a'\nlanguage = 'a'\narguments = ";
            with_servers(&format!("{server}[{arguments}]"))
        };
        assert!(with("'server', '--log_level=0'").is_ok());
        for argument in ["", "a b", "a.py", "./a", "/a", "C:a", "a;b", "$(a)", "é", &long] {
            let error = with(&format!("'{argument}'")).unwrap_err();
            assert_eq!(error, "the arguments of its program are not a few short words");
        }
        assert!(with("'a', 'b', 'c', 'd', 'e'").is_err());
    }

    #[test]
    fn a_plugin_for_another_interface_says_which_one() {
        // A newer interface can have fields that this one does not know.
        let newer = format!("future = 1\n{}", RUST.replace("^1.0", "^2.3"));
        let expected =
            "rust 1.0.0 needs a plugin interface that fits ^2.3, and this editor has 1.1.0";
        assert_eq!(Manifest::read(&newer).unwrap_err(), expected);
        assert_eq!(Head::read(&newer).unwrap().misfit().as_deref(), Some(expected));
        assert!(Manifest::read(&format!("future = 1\n{RUST}")).unwrap_err().contains("future"));
    }

    #[test]
    fn an_id_is_safe_in_a_file_name_and_a_tag() {
        for id in ["", "../a", "a/b", "A", "a b", "-a", "a-", "a--b", "1", "é"] {
            let text = RUST.replace("id = \"rust\"", &format!("id = \"{id}\""));
            assert!(Head::read(&text).is_err(), "{id}");
        }
        assert!(Head::read(&RUST.replace("id = \"rust\"", "id = \"c-sharp2\"")).is_ok());
    }

    #[test]
    fn a_program_is_a_name_and_not_a_path() {
        let long = "a".repeat(65);
        let paths = ["./a", "a/b", "/bin/sh", "a\\\\b", "C:a"];
        for program in ["", "a\\nrust: sh", "a\\u202Eb", &long].into_iter().chain(paths) {
            let text = RUST.replace("\"rust-analyzer\"", &format!("\"{program}\""));
            let error = Manifest::read(&text).unwrap_err();
            assert_eq!(error, "its program is not a short name without a folder", "{program}");
        }
    }

    #[test]
    fn a_grammar_has_a_word_as_its_name() {
        for name in ["", "a\\u0000", "a b", "a-b", "é", &"a".repeat(65)] {
            let grammar = format!("[grammar]\nname = \"{name}\"");
            let text = RUST.replace("[grammar]\nname = \"rust\"", &grammar);
            let error = Manifest::read(&text).unwrap_err();
            assert_eq!(error, "its grammar has a name that is not a word", "{name}");
        }
        assert!(Manifest::read(&RUST.replace("name = \"rust\"", "name = \"c_sharp2\"")).is_ok());
    }
}
