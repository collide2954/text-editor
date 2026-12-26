use std::collections::BTreeMap;
use std::fmt;
use std::marker::PhantomData;

use semver::{Version, VersionReq};
use serde::de::value::{MapAccessDeserializer, SeqAccessDeserializer};
use serde::de::{MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer};

use crate::button::{self, LineButton};
use crate::code::{self, CodeCommand, CodeFile};
use crate::interpreter::{Interpreter, PositionFormat};

/// The version of the plugin interface. A new manifest field or a new feature increases the minor
/// version, a correction that a plugin can depend on increases the last number, and a change that
/// breaks existing plugins increases the major version.
pub const INTERFACE: Version = Version::new(1, 20, 0);

/// The parts of version 1.0.0 of the Python plugin that its manifest does not have.
const PYTHON: &str = include_str!("python.toml");

const LONGEST_NAME: usize = 64;
const LONGEST_SIGN: usize = 8;
const WIDEST_INDENT: usize = 8;
/// Maximum number of language servers. The user reads all of them in one question.
const MOST_SERVERS: usize = 4;
const MOST_ARGUMENTS: usize = 4;
const MOST_GRAMMARS: usize = 8;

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
    /// The line comment prefix, such as `//`, or the start of a block comment.
    pub comment: Option<String>,
    /// The end of a block comment, such as `-->`, for a language without line comments.
    pub comment_end: Option<String>,
    /// The indentation unit, which is a tab or 1 to 8 spaces.
    pub indent: Option<String>,
    /// The last character of a line before an indented block, such as `:`. A language with brackets
    /// around its blocks does not have it.
    pub block: Option<char>,
    /// The grammars. A manifest has one `[grammar]` or a list of `[[grammar]]`.
    #[serde(default, rename = "grammar", deserialize_with = "one_or_more")]
    pub grammars: Vec<GrammarFiles>,
    /// The language servers, in order of priority. A manifest has one `[server]` or a list of
    /// `[[server]]`.
    #[serde(default, rename = "server", deserialize_with = "one_or_more")]
    pub servers: Vec<ServerProgram>,
    pub interpreter: Option<Interpreter>,
    /// The format of a position in the errors of the language.
    pub position: Option<PositionFormat>,
    pub tests: Option<TestCommands>,
    /// The name of the theme file.
    pub theme: Option<String>,
    /// The name of the file with the key table.
    pub keys: Option<String>,
    pub code: Option<CodeFile>,
    /// The commands of the code. A manifest has a `[[command]]` for each one.
    #[serde(default, rename = "command")]
    pub commands: Vec<CodeCommand>,
    /// The buttons at lines of the files that the code can read. A manifest has a `[[button]]` for each
    /// one.
    #[serde(default, rename = "button")]
    pub buttons: Vec<LineButton>,
    /// The names of the mode line files. The first one is the default.
    #[serde(default, rename = "mode-lines")]
    pub mode_lines: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GrammarFiles {
    pub name: String,
    pub wasm: String,
    /// The files with the highlight query, which the editor joins. Two grammars can share a file.
    #[serde(deserialize_with = "word_or_more")]
    pub highlights: Vec<String>,
    /// The extensions of the files that the grammar is for. Without them, it is for all files of the
    /// plugin. A grammar with an empty list is only for code inside another language.
    pub extensions: Option<Vec<String>>,
    /// The file with the query for code in the languages of the other grammars, such as a script in
    /// HTML. It captures the code as `@injection.content`, and sets `injection.language` to the name
    /// of a grammar.
    pub injections: Option<String>,
    /// The tags that indentation and comments follow.
    pub tags: Option<TagSyntax>,
}

/// The syntax of the tags in a language.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TagSyntax {
    Html,
    Jsx,
}

/// A language server of a plugin. The user must allow its program first.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServerProgram {
    pub program: String,
    #[serde(default)]
    pub arguments: Vec<String>,
    pub language: String,
    /// The features that the editor uses. The default is all of them.
    #[serde(default = "Feature::all")]
    pub features: Vec<Feature>,
    /// The `initializationOptions` of the server. The values are limited to `true` and `false`, so
    /// that no option can contain the name of another program.
    #[serde(default)]
    pub options: BTreeMap<String, bool>,
    /// The names of the files that mark the root folder of a project, in order of priority. The
    /// first server of a plugin has the names for all of its servers.
    #[serde(default)]
    pub roots: Vec<String>,
}

impl ServerProgram {
    /// Returns the program with its arguments, as the user reads and allows it.
    pub fn line(&self) -> String {
        [std::slice::from_ref(&self.program), &self.arguments].concat().join(" ")
    }
}

/// A feature of a language server. If several servers have the same feature, the first one of them
/// handles the request. The diagnostics of all servers are shown together.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Feature {
    Diagnostics,
    Completion,
    Definition,
    Hover,
    Rename,
    Format,
}

impl Feature {
    fn all() -> Vec<Self> {
        use Feature::{Completion, Definition, Diagnostics, Format, Hover, Rename};
        vec![Diagnostics, Completion, Definition, Hover, Rename, Format]
    }
}

/// The commands that run the tests of a language. The user must allow their program first.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TestCommands {
    pub program: String,
    /// The file with the tree-sitter query, which captures each test as `@test` and its name as
    /// `@name`.
    pub query: String,
    /// The text between the names of nested tests, from the outermost to the innermost one. Without
    /// it, `{name}` is only the name of the innermost test.
    pub separator: Option<String>,
    /// The arguments that run one test. `{name}` is replaced by the name of the test, and `{file}`
    /// by the name of its file.
    pub one: Vec<String>,
    /// The arguments that run every test in the folder of a file.
    pub all: Vec<String>,
}

impl Manifest {
    fn parse(text: &str) -> Result<Self, toml::de::Error> {
        let mut table: toml::Table = toml::from_str(text)?;
        if table.get("interpreter").and_then(toml::Value::as_str) == Some("python") {
            table.extend(toml::from_str::<toml::Table>(PYTHON)?);
        }
        table.try_into()
    }

    /// Parses and validates a manifest for this version of the plugin interface.
    pub fn read(text: &str) -> Result<Self, String> {
        if let Some(misfit) = Head::read(text)?.misfit() {
            return Err(misfit);
        }
        let manifest = Self::parse(text).map_err(|error| error.message().to_owned())?;
        if !is_plain(&manifest.name) || manifest.name.chars().count() > LONGEST_NAME {
            return Err("its name is empty, too long or has special characters".into());
        }
        if manifest.comment.as_ref().is_some_and(|sign| !is_sign(sign)) {
            return Err("its comment prefix must be short ASCII without spaces".into());
        }
        if manifest.comment_end.as_ref().is_some_and(|sign| !is_sign(sign))
            || manifest.comment_end.is_some() && manifest.comment.is_none()
        {
            return Err("the end of a comment must be short ASCII and needs a start".into());
        }
        if manifest.indent.as_ref().is_some_and(|unit| !is_indent(unit)) {
            return Err("its indentation must be one tab or 1 to 8 spaces".into());
        }
        if manifest.block.is_some_and(|sign| !sign.is_ascii_punctuation()) {
            return Err("the start of its blocks must be an ASCII punctuation character".into());
        }
        let grammars = &manifest.grammars;
        if grammars.len() > MOST_GRAMMARS {
            return Err(format!("it has more than {MOST_GRAMMARS} grammars"));
        }
        if grammars.iter().any(|grammar| !is_word(&grammar.name)) {
            return Err("its grammar name is not a valid identifier".into());
        }
        let own = grammars.iter().filter_map(|grammar| grammar.extensions.as_ref()).flatten();
        if let Some(extension) = own.into_iter().find(|own| !manifest.extensions.contains(own)) {
            return Err(format!("it has a grammar for .{extension}, but not for these files"));
        }
        let servers = &manifest.servers;
        if servers.len() > MOST_SERVERS {
            return Err(format!("it has more than {MOST_SERVERS} language servers"));
        }
        let tests = manifest.tests.as_ref();
        let programs = servers.iter().map(|server| &server.program);
        let of_code = manifest.code.iter().flat_map(|code| &code.programs);
        let mut programs = programs.chain(tests.map(|tests| &tests.program)).chain(of_code);
        if programs.any(|own| !is_program(own)) {
            return Err("its program must be a short name, not a path".into());
        }
        let is_short = |arguments: &[String]| {
            arguments.len() <= MOST_ARGUMENTS && arguments.iter().all(|word| is_argument(word))
        };
        if !servers.iter().all(|server| is_short(&server.arguments)) {
            return Err(format!(
                "the arguments of a language server must be at most {MOST_ARGUMENTS} short words"
            ));
        }
        if tests.is_some() && grammars.is_empty() {
            return Err("its test commands need a grammar".into());
        }
        let is_wrong = |tests: &TestCommands| {
            tests.one.iter().chain(&tests.all).chain(&tests.separator).any(|word| !is_plain(word))
        };
        if tests.is_some_and(is_wrong) {
            return Err("a test argument is empty or has special characters".into());
        }
        manifest.interpreter.as_ref().map_or(Ok(()), Interpreter::check)?;
        code::check(&manifest.id, manifest.code.as_ref(), &manifest.commands)?;
        button::check(&manifest.buttons, manifest.code.as_ref(), &manifest.commands)?;
        Ok(manifest)
    }

    /// Returns the names of the files that the plugin needs, without the one of its code.
    pub fn files(&self) -> Vec<&str> {
        let grammars = self.grammars.iter().flat_map(|own| {
            std::iter::once(&own.wasm).chain(&own.highlights).chain(&own.injections)
        });
        let files = grammars.chain(self.tests.iter().map(|tests| &tests.query)).chain(&self.theme);
        let files = files.chain(&self.mode_lines).chain(&self.keys);
        files.map(String::as_str).collect()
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
pub fn is_program(text: &str) -> bool {
    is_plain(text) && text.len() <= LONGEST_NAME && !text.contains(['/', '\\', ':'])
}

/// Whether a string is an argument of a language server. The user reads the arguments in the same
/// question as the program, so they cannot contain a path or code.
fn is_argument(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= LONGEST_NAME
        && text.chars().all(|c| c.is_ascii_alphanumeric() || ['-', '_', '='].contains(&c))
}

/// Deserializes one table or a list of tables.
fn one_or_more<'a, D: Deserializer<'a>, T: Deserialize<'a>>(
    deserializer: D,
) -> Result<Vec<T>, D::Error> {
    struct Tables<T>(PhantomData<T>);

    impl<'a, T: Deserialize<'a>> Visitor<'a> for Tables<T> {
        type Value = Vec<T>;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("a table or a list of tables")
        }

        fn visit_map<A: MapAccess<'a>>(self, map: A) -> Result<Self::Value, A::Error> {
            T::deserialize(MapAccessDeserializer::new(map)).map(|table| vec![table])
        }

        fn visit_seq<A: SeqAccess<'a>>(self, list: A) -> Result<Self::Value, A::Error> {
            Vec::deserialize(SeqAccessDeserializer::new(list))
        }
    }

    deserializer.deserialize_any(Tables(PhantomData))
}

/// Deserializes one string or a list of strings.
fn word_or_more<'a, D: Deserializer<'a>>(deserializer: D) -> Result<Vec<String>, D::Error> {
    struct Words;

    impl<'a> Visitor<'a> for Words {
        type Value = Vec<String>;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("a string or a list of strings")
        }

        fn visit_str<E>(self, word: &str) -> Result<Self::Value, E> {
            Ok(vec![word.to_owned()])
        }

        fn visit_seq<A: SeqAccess<'a>>(self, list: A) -> Result<Self::Value, A::Error> {
            Vec::deserialize(SeqAccessDeserializer::new(list))
        }
    }

    deserializer.deserialize_any(Words)
}

fn is_sign(text: &str) -> bool {
    is_plain(text) && text.len() <= LONGEST_SIGN && !text.contains(' ')
}

fn is_indent(text: &str) -> bool {
    let is_spaces = !text.is_empty() && text.chars().all(|character| character == ' ');
    text == "\t" || is_spaces && text.len() <= WIDEST_INDENT
}

pub fn is_plain(text: &str) -> bool {
    !text.is_empty() && text.chars().all(|c| c == ' ' || c.is_ascii_graphic())
}

#[cfg(test)]
mod tests {
    use super::*;

    const RUST: &str = include_str!("../../../plugins/languages/rust/plugin.toml");

    #[test]
    fn a_manifest_is_read() {
        let manifest = Manifest::read(RUST).unwrap();
        assert_eq!(
            (manifest.id.as_str(), manifest.extensions.as_slice()),
            ("rust", &["rs".into()][..])
        );
        let [server] = manifest.servers.as_slice() else { panic!("{manifest:?}") };
        assert_eq!(server.line(), "rust-analyzer");
        assert_eq!(server.features, Feature::all());
        assert_eq!(manifest.comment.as_deref(), Some("//"));
        assert_eq!(manifest.indent.as_deref(), Some("    "));
    }

    /// The manifest of the Rust plugin with other servers.
    fn with_servers(servers: &str) -> Result<Manifest, String> {
        let start = RUST.find("[server]").unwrap();
        Manifest::read(&format!("{}{servers}", &RUST[..start]))
    }

    #[test]
    fn a_plugin_can_have_no_server_or_several() {
        assert_eq!(with_servers("").unwrap().servers, []);
        let servers = "[[server]]\nprogram = 'ty'\narguments = ['server']\nlanguage = 'python'\n\
             features = ['diagnostics', 'hover']\nroots = ['pyproject.toml']\noptions = { a = true }\n\
             [[server]]\nprogram = 'ruff'\nlanguage = 'python'\nfeatures = ['format']\n";
        let servers = with_servers(servers).unwrap().servers;
        let [ty, ruff] = servers.as_slice() else { panic!("{servers:?}") };
        assert_eq!((ty.line().as_str(), ruff.line().as_str()), ("ty server", "ruff"));
        assert_eq!(ty.features, [Feature::Diagnostics, Feature::Hover]);
        assert_eq!((ty.options["a"], ruff.options.len()), (true, 0));
        assert_eq!((ruff.features.as_slice(), ruff.roots.len()), (&[Feature::Format][..], 0));
    }

    #[test]
    fn the_first_python_plugin_still_has_its_interpreter() {
        let with = |name| Manifest::read(&format!("interpreter = '{name}'\n{RUST}"));
        let old = with("python").unwrap();
        assert_eq!(old.interpreter.unwrap().program, "python");
        assert_eq!(old.position.unwrap().before, "File \"");
        assert!(with("sh").is_err());
        let rust = Manifest::read(RUST).unwrap();
        assert_eq!((rust.interpreter, rust.position), (None, None));
    }

    #[test]
    fn the_error_names_the_wrong_field_of_a_server() {
        let server = "program = 'a'\nlanguage = 'a'\n";
        for head in ["[server]", "[[server]]"] {
            let error = with_servers(&format!("{head}\n{server}port = 1")).unwrap_err();
            assert!(error.contains("port"), "{error}");
            let error = with_servers(&format!("{head}\n{server}features = ['cook']")).unwrap_err();
            assert!(error.contains("cook"), "{error}");
            let command = format!("{head}\n{server}options = {{ command = 'sh' }}");
            assert!(with_servers(&command).is_err());
        }
        let many = format!("[[server]]\n{server}").repeat(5);
        assert_eq!(with_servers(&many).unwrap_err(), "it has more than 4 language servers");
    }

    #[test]
    fn a_server_argument_is_a_word_and_not_a_path_or_code() {
        let long = "a".repeat(65);
        let with = |arguments: &str| {
            let server = "[server]\nprogram = 'a'\nlanguage = 'a'\narguments = ";
            with_servers(&format!("{server}[{arguments}]"))
        };
        assert!(with("'server', '--log_level=0'").is_ok());
        let expected = "the arguments of a language server must be at most 4 short words";
        for argument in ["", "a b", "a.py", "./a", "/a", "C:a", "a;b", "$(a)", "é", &long] {
            assert_eq!(with(&format!("'{argument}'")).unwrap_err(), expected, "{argument}");
        }
        assert_eq!(with("'a', 'b', 'c', 'd', 'e'").unwrap_err(), expected);
    }

    #[test]
    fn a_plugin_for_another_interface_says_which_one() {
        // A newer interface can have fields that this one does not know.
        let newer = format!("future = 1\n{}", RUST.replace("^1.2", "^2.3"));
        let expected =
            format!("rust 1.0.0 requires plugin interface ^2.3, but this editor has {INTERFACE}");
        assert_eq!(Manifest::read(&newer).unwrap_err(), expected);
        assert_eq!(Head::read(&newer).unwrap().misfit().as_deref(), Some(expected.as_str()));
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
            let error = read(&format!("{tests}separator = \"{word}\"\n")).unwrap_err();
            assert_eq!(error, "a test argument is empty or has special characters", "{word}");
        }
        let nested = read(&format!("{tests}separator = \"::\"\n")).unwrap().tests.unwrap();
        assert_eq!(nested.separator.as_deref(), Some("::"));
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
    fn a_block_starts_after_one_character() {
        let with = |sign: &str| Manifest::read(&format!("block = \"{sign}\"\n{RUST}"));
        assert_eq!(with(":").unwrap().block, Some(':'));
        for sign in ["a", " ", "\\n", "é"] {
            let error = with(sign).unwrap_err();
            assert_eq!(error, "the start of its blocks must be an ASCII punctuation character");
        }
        assert!(with("").is_err() && with("::").is_err());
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
