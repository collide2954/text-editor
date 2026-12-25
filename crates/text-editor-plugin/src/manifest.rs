use semver::{Version, VersionReq};
use serde::Deserialize;

/// The version of the plugin interface. A new manifest field or a new feature increases the minor
/// version, and a change that breaks existing plugins increases the major version.
pub const INTERFACE: Version = Version::new(1, 3, 0);

const LONGEST_NAME: usize = 64;
const LONGEST_SIGN: usize = 8;
const WIDEST_INDENT: usize = 8;

/// The fields of a manifest that every version of the editor can read.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Head {
    pub id: String,
    pub version: Version,
    /// The compatible versions of the plugin interface.
    pub interface: VersionReq,
}

impl Head {
    pub fn read(text: &str) -> Result<Self, String> {
        let head: Self = toml::from_str(text).map_err(|error| error.message().to_owned())?;
        if !is_id(&head.id) {
            return Err("its id must start with a-z and use a-z, 0-9 and single hyphens".into());
        }
        if head.version.to_string().len() > LONGEST_NAME {
            return Err("its version is too long".into());
        }
        Ok(head)
    }

    /// Returns an error message if the plugin is not compatible with this version of the editor.
    pub fn misfit(&self) -> Option<String> {
        let Self { id, version, interface } = self;
        (!interface.matches(&INTERFACE)).then(|| {
            format!(
                "{id} {version} requires plugin interface {interface}, but this editor has {INTERFACE}"
            )
        })
    }
}

/// The contents of `plugin.toml`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub id: String,
    pub name: String,
    pub version: Version,
    pub interface: VersionReq,
    /// The extensions of the files that the plugin is for. A theme does not have any.
    #[serde(default)]
    pub extensions: Vec<String>,
    /// The line comment prefix, such as `//`.
    pub comment: Option<String>,
    /// The indentation unit, which is a tab or 1 to 8 spaces.
    pub indent: Option<String>,
    pub grammar: Option<GrammarFiles>,
    pub server: Option<ServerProgram>,
    pub tests: Option<TestCommands>,
    /// The name of the theme file.
    pub theme: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GrammarFiles {
    pub name: String,
    pub wasm: String,
    pub highlights: String,
}

/// The language server of a plugin. The user must allow its program first.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServerProgram {
    pub program: String,
    pub language: String,
    /// The names of the files that mark the root folder of a project, in order of priority.
    pub roots: Vec<String>,
}

/// The commands that run the tests of a language. The user must allow their program first.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TestCommands {
    pub program: String,
    /// The file with the tree-sitter query, which captures each test as `@test` and its name as
    /// `@name`.
    pub query: String,
    /// The arguments that run one test. `{name}` is replaced by the name of the test, and `{file}`
    /// by the name of its file.
    pub one: Vec<String>,
    /// The arguments that run every test in the folder of a file.
    pub all: Vec<String>,
}

impl Manifest {
    /// Parses and validates a manifest for this version of the plugin interface.
    pub fn read(text: &str) -> Result<Self, String> {
        if let Some(misfit) = Head::read(text)?.misfit() {
            return Err(misfit);
        }
        let manifest: Self = toml::from_str(text).map_err(|error| error.message().to_owned())?;
        if !is_plain(&manifest.name) || manifest.name.chars().count() > LONGEST_NAME {
            return Err("its name is empty, too long or has special characters".into());
        }
        if manifest.comment.as_ref().is_some_and(|sign| !is_sign(sign)) {
            return Err("its comment prefix must be short ASCII without spaces".into());
        }
        if manifest.indent.as_ref().is_some_and(|unit| !is_indent(unit)) {
            return Err("its indentation must be one tab or 1 to 8 spaces".into());
        }
        if manifest.grammar.as_ref().is_some_and(|grammar| !is_word(&grammar.name)) {
            return Err("its grammar name is not a valid identifier".into());
        }
        let server = manifest.server.as_ref().map(|server| &server.program);
        let tests = manifest.tests.as_ref();
        if server.into_iter().chain(tests.map(|tests| &tests.program)).any(|own| !is_program(own)) {
            return Err("its program must be a short name, not a path".into());
        }
        if tests.is_some() && manifest.grammar.is_none() {
            return Err("its test commands need a grammar".into());
        }
        if tests.is_some_and(|tests| tests.one.iter().chain(&tests.all).any(|word| !is_plain(word)))
        {
            return Err("a test argument is empty or has special characters".into());
        }
        Ok(manifest)
    }
}

/// Whether a string is a valid plugin ID, which is also a part of file names and Git tags.
pub fn is_id(text: &str) -> bool {
    let is_part = |part: &str| {
        !part.is_empty() && part.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
    };
    text.len() <= LONGEST_NAME
        && text.starts_with(|first: char| first.is_ascii_lowercase())
        && text.split('-').all(is_part)
}

/// Whether a string is a valid grammar name, which is also a part of a symbol in the WebAssembly
/// module.
fn is_word(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= LONGEST_NAME
        && text.chars().all(|c| c == '_' || c.is_ascii_alphanumeric())
}

/// Whether a string is the name of a program that the system finds in `PATH`. A path could point to
/// a file in the opened project, which the user has not allowed. Special characters are refused,
/// because a prompt shows the name and a file stores each allowed program on its own line.
fn is_program(text: &str) -> bool {
    is_plain(text) && text.len() <= LONGEST_NAME && !text.contains(['/', '\\', ':'])
}

fn is_sign(text: &str) -> bool {
    is_plain(text) && text.len() <= LONGEST_SIGN && !text.contains(' ')
}

fn is_indent(text: &str) -> bool {
    let is_spaces = !text.is_empty() && text.chars().all(|character| character == ' ');
    text == "\t" || is_spaces && text.len() <= WIDEST_INDENT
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
        assert_eq!(manifest.indent.as_deref(), Some("    "));
    }

    #[test]
    fn a_plugin_for_another_interface_says_which_one() {
        // A newer interface can have fields that this one does not know.
        let newer = format!("future = 1\n{}", RUST.replace("^1.2", "^2.3"));
        let expected = "rust 1.0.0 requires plugin interface ^2.3, but this editor has 1.3.0";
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
            assert_eq!(error, "its program must be a short name, not a path", "{program}");
        }
    }

    #[test]
    fn test_commands_need_a_grammar_a_program_and_plain_words() {
        let tests = "[tests]\nprogram = \"a\"\nquery = \"a.scm\"\none = [\"{name}\"]\nall = []\n";
        let read = |tests: &str| Manifest::read(&format!("{RUST}{tests}"));
        assert_eq!(read(tests).unwrap().tests.unwrap().one, ["{name}"]);
        let program = read(&tests.replace("\"a\"", "\"./a\"")).unwrap_err();
        assert_eq!(program, "its program must be a short name, not a path");
        for word in ["", "a\\nb", "\\u001b", "\\u202E"] {
            let error = read(&tests.replace("{name}", word)).unwrap_err();
            assert_eq!(error, "a test argument is empty or has special characters", "{word}");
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
            assert_eq!(error, "its comment prefix must be short ASCII without spaces", "{sign}");
        }
        assert_eq!(with("--").unwrap().comment.as_deref(), Some("--"));
        assert_eq!(Manifest::read(&RUST.replace("comment", "# ")).unwrap().comment, None);
    }

    #[test]
    fn an_indentation_is_a_tab_or_some_spaces() {
        let with = |unit: &str| {
            let indent = format!("indent = \"{unit}\"");
            Manifest::read(&RUST.replace("indent = \"    \"", &indent))
        };
        for unit in ["", "\\t\\t", "\\t ", "a", "\\n", "\\u00a0", "         "] {
            let error = with(unit).unwrap_err();
            assert_eq!(error, "its indentation must be one tab or 1 to 8 spaces", "{unit:?}");
        }
        for (unit, expected) in [("\\t", "\t"), (" ", " "), ("        ", "        ")] {
            assert_eq!(with(unit).unwrap().indent.as_deref(), Some(expected));
        }
        let without = RUST.replace("indent = \"    \"\n", "");
        assert_eq!(Manifest::read(&without).unwrap().indent, None);
    }

    #[test]
    fn a_grammar_has_a_word_as_its_name() {
        for name in ["", "a\\u0000", "a b", "a-b", "é", &"a".repeat(65)] {
            let grammar = format!("[grammar]\nname = \"{name}\"");
            let text = RUST.replace("[grammar]\nname = \"rust\"", &grammar);
            let error = Manifest::read(&text).unwrap_err();
            assert_eq!(error, "its grammar name is not a valid identifier", "{name}");
        }
        assert!(Manifest::read(&RUST.replace("name = \"rust\"", "name = \"c_sharp2\"")).is_ok());
    }
}
