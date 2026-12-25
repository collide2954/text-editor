use semver::{Version, VersionReq};
use serde::Deserialize;

/// The version of what plugins and the editor expect from each other. A new field of a manifest or
/// a new ability raises the second number, and a change that breaks a plugin raises the first one.
pub const INTERFACE: Version = Version::new(1, 1, 0);

const LONGEST_NAME: usize = 64;
const LONGEST_SIGN: usize = 8;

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
    /// The sign that starts a comment until the end of the line.
    pub comment: Option<String>,
    pub grammar: Option<GrammarFiles>,
    pub server: Option<ServerProgram>,
    pub tests: Option<TestCommands>,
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
    pub language: String,
    /// The names that mark the folder of a project, with the most important one first.
    pub roots: Vec<String>,
}

/// The commands for the tests of a language. The user has to allow their program first.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TestCommands {
    pub program: String,
    /// The file with the rules that find each `@test` with its `@name` in the tree of the grammar.
    pub query: String,
    /// The words after the program for one test. `{name}` stands for its name, and `{file}` for the
    /// name of its file.
    pub one: Vec<String>,
    /// The words for all tests in the folder of a file.
    pub all: Vec<String>,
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
        if manifest.comment.as_ref().is_some_and(|sign| !is_sign(sign)) {
            return Err("its comment sign is not a few signs without spaces".into());
        }
        if manifest.grammar.as_ref().is_some_and(|grammar| !is_word(&grammar.name)) {
            return Err("its grammar has a name that is not a word".into());
        }
        let server = manifest.server.as_ref().map(|server| &server.program);
        let tests = manifest.tests.as_ref();
        if server.into_iter().chain(tests.map(|tests| &tests.program)).any(|own| !is_program(own)) {
            return Err("its program is not a short name without a folder".into());
        }
        if tests.is_some() && manifest.grammar.is_none() {
            return Err("its test commands need a grammar".into());
        }
        if tests.is_some_and(|tests| tests.one.iter().chain(&tests.all).any(|word| !is_plain(word)))
        {
            return Err("its test commands have a word with special characters".into());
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

fn is_sign(text: &str) -> bool {
    is_plain(text) && text.len() <= LONGEST_SIGN && !text.contains(' ')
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
        assert_eq!(manifest.server.unwrap().program, "rust-analyzer");
        assert_eq!(manifest.comment.as_deref(), Some("//"));
    }

    #[test]
    fn a_plugin_for_another_interface_says_which_one() {
        // A newer interface can have fields that this one does not know.
        let newer = format!("future = 1\n{}", RUST.replace("^1.1", "^2.3"));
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
    fn test_commands_need_a_grammar_a_program_and_plain_words() {
        let tests = "[tests]\nprogram = \"a\"\nquery = \"a.scm\"\none = [\"{name}\"]\nall = []\n";
        let read = |tests: &str| Manifest::read(&format!("{RUST}{tests}"));
        assert_eq!(read(tests).unwrap().tests.unwrap().one, ["{name}"]);
        let program = read(&tests.replace("\"a\"", "\"./a\"")).unwrap_err();
        assert_eq!(program, "its program is not a short name without a folder");
        for word in ["", "a\\nb", "\\u001b", "\\u202E"] {
            let error = read(&tests.replace("{name}", word)).unwrap_err();
            assert_eq!(error, "its test commands have a word with special characters", "{word}");
        }
        let bare =
            "id = \"a\"\nname = \"A\"\nversion = \"1.0.0\"\ninterface = \"1\"\nextensions = []\n";
        let error = Manifest::read(&format!("{bare}{tests}")).unwrap_err();
        assert_eq!(error, "its test commands need a grammar");
    }

    #[test]
    fn a_comment_starts_with_a_short_sign() {
        let with = |sign: &str| {
            Manifest::read(&RUST.replace("comment = \"//\"", &format!("comment = \"{sign}\"")))
        };
        for sign in ["", " ", "# ", " #", "a\\nb", "é", "123456789"] {
            let error = with(sign).unwrap_err();
            assert_eq!(error, "its comment sign is not a few signs without spaces", "{sign}");
        }
        assert_eq!(with("--").unwrap().comment.as_deref(), Some("--"));
        assert_eq!(Manifest::read(&RUST.replace("comment", "# ")).unwrap().comment, None);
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
