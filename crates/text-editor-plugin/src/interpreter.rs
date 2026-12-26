use serde::Deserialize;

use crate::manifest::{is_plain, is_program};

const LONGEST_SCRIPT: usize = 4096;
const LONGEST_SIGN: usize = 64;
/// Maximum number of signs in each list.
const MOST_SIGNS: usize = 32;

/// The interpreter that runs the code of a language in the terminal. A project can have its own
/// version of it in an environment, together with its packages.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Interpreter {
    /// The name of the program, which the user must allow.
    pub program: String,
    /// The name of the program in `PATH` on Linux, such as `python3`. It is `program` with a number,
    /// so that the user knows what the approval is for.
    pub linux: Option<String>,
    /// The names of the programs that are the interpreter while they run. A version can follow, as in
    /// `python3.14`.
    pub names: Vec<String>,
    /// The prompts for new code. `{number}` stands for a number.
    pub prompts: Vec<String>,
    /// The prompts for the next line of incomplete code. Spaces can come before them.
    #[serde(default)]
    pub continuations: Vec<String>,
    /// The words that start a block. After a line with one of them, an empty line ends the block.
    #[serde(default)]
    pub blocks: Vec<String>,
    /// The starts of a line that is incomplete without the next one, such as `@` before a function.
    #[serde(default)]
    pub unfinished: Vec<String>,
    /// The input that runs `script`, where `{file}` is replaced by the path of its file.
    pub load: String,
    /// The script that runs code with several lines, because the prompt accepts only one statement.
    /// `{text}` is replaced by the code, `{path}` by the path of its file, and `{line}` by the number
    /// of lines before it. The texts are string literals in ASCII, in which a backslash, `U` and 8
    /// hexadecimal digits stand for any other character.
    pub script: String,
}

impl Interpreter {
    /// Returns an error message if a field is not valid.
    pub(crate) fn check(&self) -> Result<(), String> {
        let Self { program, linux, names, prompts, .. } = self;
        if !is_program(program) {
            return Err("its interpreter must be a short name, not a path".into());
        }
        let is_version = |name: &String| {
            let version = name.strip_prefix(program.as_str());
            version.is_some_and(|version| version.bytes().all(|byte| byte.is_ascii_digit()))
        };
        if !linux.iter().all(is_version) {
            return Err("the interpreter on Linux must have the same name with a number".into());
        }
        if names.is_empty() || prompts.is_empty() {
            return Err("its interpreter needs a name and a prompt".into());
        }
        let signs = [names, prompts, &self.continuations, &self.blocks, &self.unfinished];
        let is_short = |sign: &String| is_plain(sign) && sign.len() <= LONGEST_SIGN;
        if !signs.iter().all(|signs| signs.len() <= MOST_SIGNS && signs.iter().all(is_short)) {
            return Err("a sign of its interpreter is empty, too long or not ASCII".into());
        }
        if !is_plain(&self.load) || !self.load.contains("{file}") {
            return Err("the input that loads its script must be one line with {file}".into());
        }
        if self.script.len() > LONGEST_SCRIPT || !self.script.contains("{text}") {
            return Err("the script of its interpreter must be short and contain {text}".into());
        }
        Ok(())
    }
}

/// The format of a position in the errors of a language, such as `File "{file}", line {line}`. The
/// editor always finds the format `file:line`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(try_from = "String")]
pub struct PositionFormat {
    /// The text before the path.
    pub before: String,
    /// The text between the path and the line.
    pub between: String,
    /// The text after the line.
    pub after: String,
}

impl TryFrom<String> for PositionFormat {
    type Error = &'static str;

    fn try_from(format: String) -> Result<Self, Self::Error> {
        let parts = format.split_once("{file}").and_then(|(before, rest)| {
            let (between, after) = rest.split_once("{line}")?;
            (!before.is_empty() && !between.is_empty()).then_some((before, between, after))
        });
        let (before, between, after) = parts
            .filter(|_| is_plain(&format))
            .ok_or("a position must have a text, {file}, another text and {line}")?;
        Ok(Self { before: before.into(), between: between.into(), after: after.into() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn python() -> Interpreter {
        #[derive(Deserialize)]
        struct Own {
            interpreter: Interpreter,
        }
        let manifest = include_str!("../../../plugins/languages/python/plugin.toml");
        toml::from_str::<Own>(manifest).unwrap().interpreter
    }

    #[test]
    fn an_interpreter_has_a_name_that_the_user_can_judge() {
        assert_eq!(python().check(), Ok(()));
        let with = |program: &str, linux: Option<&str>| {
            let own = Interpreter {
                program: program.into(),
                linux: linux.map(str::to_owned),
                ..python()
            };
            own.check().is_ok()
        };
        assert!(with("R", None) && with("python", Some("python3")));
        assert!(!with("./python", None) && !with("a/python", None));
        for other in ["sh", "python-x", "python3;sh", "python3.sh"] {
            assert!(!with("python", Some(other)), "{other}");
        }
    }

    #[test]
    fn the_texts_of_an_interpreter_are_short_and_complete() {
        let wrong: [fn(&mut Interpreter); 8] = [
            |own| own.names.clear(),
            |own| own.prompts.clear(),
            |own| own.prompts.push(String::new()),
            |own| own.blocks.push("a\n".into()),
            |own| own.unfinished = vec!["@".into(); MOST_SIGNS + 1],
            |own| own.load = "exec()".into(),
            |own| own.load.push('\r'),
            |own| own.script = "pass".into(),
        ];
        for change in wrong {
            let mut own = python();
            change(&mut own);
            assert!(own.check().is_err(), "{own:?}");
        }
    }

    #[test]
    fn a_position_has_a_path_and_then_a_line() {
        let read = |format: &str| PositionFormat::try_from(format.to_owned());
        let own = read("(from {file}#{line})").unwrap();
        assert_eq!([own.before, own.between, own.after], ["(from ", "#", ")"]);
        for wrong in [
            "",
            "{file}:{line}",
            "in {file}{line}",
            "{line} of {file}",
            "a {file} b",
            "\t{file}:{line}",
        ] {
            assert!(read(wrong).is_err(), "{wrong}");
        }
    }
}
