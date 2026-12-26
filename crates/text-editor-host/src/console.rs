//! Input for the interpreter in a terminal.

use std::collections::VecDeque;
use std::fmt::Write as _;
use std::fs;
use std::io;
use std::time::{Duration, Instant};

use tempfile::TempDir;
use text_editor_protocol::Code;

/// Interval between two checks of the program in the terminal while code waits.
pub const PAUSE: Duration = Duration::from_millis(200);
/// Maximum time until the terminal shows the typed code. Until then, the prompt on the screen can be
/// the one before the code.
const ECHO: Duration = Duration::from_secs(1);
/// Maximum time that the code waits for another program, or for an incomplete line in the terminal.
const PATIENCE: Duration = Duration::from_secs(2);
/// Maximum time from the start of the interpreter to its first prompt.
const START: Duration = Duration::from_secs(20);

/// The keywords that start a block. In the interpreter, an empty line ends the block.
const BLOCKS: [&str; 8] = ["async", "class", "def", "for", "if", "try", "while", "with"];

/// The line of the terminal that contains the cursor.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Sight {
    pub before: String,
    pub after: String,
    /// The number of lines above it, including the scrollback.
    pub row: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Place {
    /// An empty prompt of the interpreter.
    Prompt,
    /// A prompt with incomplete code.
    Unfinished,
    Other,
}

impl Sight {
    fn place(&self) -> Place {
        let line = self.before.trim_start();
        let numbered = line.strip_prefix("In [").and_then(|rest| rest.split_once("]: "));
        let is_number = |text: &str| text.bytes().all(|byte| byte.is_ascii_digit());
        let rest = match (self.before.strip_prefix(">>> "), numbered) {
            (Some(rest), _) => Some(rest),
            (_, Some((number, rest))) if is_number(number) => Some(rest),
            _ => None,
        };
        match rest {
            Some("") if self.after.trim().is_empty() => Place::Prompt,
            Some(_) => Place::Unfinished,
            None if self.before.starts_with("... ") || line.starts_with("...: ") => {
                Place::Unfinished
            }
            None => Place::Other,
        }
    }
}

/// An action of the terminal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    /// Starts an interpreter in the shell.
    Start(String),
    Type(String),
    Notice(String),
}

/// The code that waits for the interpreter in a terminal. The interpreter receives it as typed
/// input, one piece after the other.
#[derive(Debug, Default)]
pub struct Console {
    /// Each piece of code with the time of its request.
    waiting: VecDeque<(Code, Instant)>,
    /// The time at which the shell received the command that starts the interpreter.
    started: Option<Instant>,
    /// Whether the interpreter was running while the code waited. If it ends, the code is dropped,
    /// because a new interpreter does not have the names of the old one.
    has_interpreter: bool,
    /// Whether the user has seen the notice that the code waits.
    is_told: bool,
    /// The time at which an incomplete line was first seen.
    unfinished: Option<Instant>,
    /// The row and the time of the last typed code.
    typed: Option<(usize, Instant)>,
    /// The time of the last check.
    checked: Option<Instant>,
    /// The temporary folder for code with several lines.
    folder: Option<TempDir>,
}

impl Console {
    pub fn add(&mut self, code: Code, now: Instant) {
        self.waiting.push_back((code, now));
        self.checked = None;
    }

    pub fn is_waiting(&self) -> bool {
        !self.waiting.is_empty()
    }

    /// Returns the time of the request for the first piece of code that waits.
    pub fn asked(&self) -> Option<Instant> {
        self.waiting.front().map(|(_, asked)| *asked)
    }

    /// Checks whether the interpreter can receive the first piece of code. `program` returns the
    /// name of the foreground program, unless it is the shell.
    pub fn step(
        &mut self,
        sight: &Sight,
        program: impl FnOnce() -> Option<String>,
        now: Instant,
    ) -> Option<Step> {
        let asked = self.asked()?;
        let place = sight.place();
        let is_since = |then: Instant, limit| now.duration_since(then) >= limit;
        if place == Place::Prompt {
            if self.typed.is_some_and(|(row, then)| row == sight.row && !is_since(then, ECHO)) {
                return None;
            }
        } else if self.checked.is_some_and(|then| !is_since(then, PAUSE)) {
            return None;
        }
        self.checked = Some(now);
        if place != Place::Unfinished {
            self.unfinished = None;
        }
        let Some(program) = program() else {
            return match self.started {
                _ if self.has_interpreter => Some(self.give_up("Python ended")),
                Some(then) if is_since(then, START) => Some(self.give_up("Python did not start")),
                Some(_) => None,
                None => {
                    self.started = Some(now);
                    Some(Step::Start(self.waiting.front()?.0.interpreter.clone()))
                }
            };
        };
        match place {
            Place::Prompt => {
                let (code, _) = self.waiting.pop_front()?;
                self.typed = Some((sight.row, now));
                self.started = None;
                self.has_interpreter = self.is_waiting();
                self.is_told = false;
                let input = self.input(&code);
                Some(input.map_or_else(|error| Step::Notice(error.to_string()), Step::Type))
            }
            Place::Unfinished => {
                let then = *self.unfinished.get_or_insert(now);
                let is_late = is_since(then, PATIENCE);
                is_late.then(|| self.give_up("The line in the terminal is incomplete"))
            }
            Place::Other if is_python(&program) => {
                self.has_interpreter = true;
                match self.started {
                    Some(then) if is_since(then, START) => {
                        Some(self.give_up("Python did not show a prompt"))
                    }
                    None if !self.is_told && is_since(asked, ECHO) => {
                        self.is_told = true;
                        Some(Step::Notice("Python is busy, and runs the code afterwards".into()))
                    }
                    _ => None,
                }
            }
            Place::Other => is_since(asked, PATIENCE)
                .then(|| self.give_up(&format!("{program} is running in the terminal"))),
        }
    }

    fn give_up(&mut self, reason: &str) -> Step {
        self.waiting.clear();
        self.started = None;
        self.has_interpreter = false;
        self.is_told = false;
        self.unfinished = None;
        Step::Notice(format!("{reason}, so the code did not run"))
    }

    /// Returns the input that runs the code. A prompt accepts only one statement and completes a
    /// name at a tab, so code with several lines or a tab is written to a file.
    fn input(&mut self, code: &Code) -> io::Result<String> {
        let text = &code.text;
        if !text.contains(char::is_control) {
            let word = text.split(|c: char| !c.is_alphanumeric()).next().unwrap_or_default();
            let end = if BLOCKS.contains(&word) { "\r\r" } else { "\r" };
            return Ok(format!("{text}{end}"));
        }
        let folder = match self.folder.take() {
            Some(folder) => folder,
            None => tempfile::Builder::new().prefix("text-editor-").tempdir()?,
        };
        let file = self.folder.insert(folder).path().join("code.py");
        fs::write(&file, script(code))?;
        Ok(format!("exec(open({}).read())\r", literal(&file.display().to_string())))
    }
}

/// Returns a script that runs the code with the global names of the prompt. It prints the value of
/// the last expression as the prompt does, and an error has the line numbers of the file. The script
/// does not define any names. It is ASCII, because the encoding that Python expects depends on the
/// system.
fn script(Code { text, line, path, .. }: &Code) -> String {
    format!(include_str!("console.py"), line = line, path = literal(path), text = literal(text))
}

/// Returns an ASCII string literal of Python.
fn literal(text: &str) -> String {
    let mut literal = String::from("\"");
    for c in text.chars() {
        if matches!(c, ' '..='~') && !matches!(c, '"' | '\\') {
            literal.push(c);
        } else {
            let _ = write!(literal, "\\U{:08x}", u32::from(c));
        }
    }
    literal.push('"');
    literal
}

fn is_python(program: &str) -> bool {
    let program = program.to_lowercase();
    program.contains("python") || program.starts_with("pypy")
}

#[cfg(test)]
mod tests {
    use super::*;

    const PYTHON: Option<&str> = Some("python3.14");

    /// A console with a clock that only the test advances.
    struct Test {
        console: Console,
        now: Instant,
    }

    impl Test {
        fn new() -> Self {
            Self { console: Console::default(), now: Instant::now() }
        }

        fn add(&mut self, text: &str) {
            let (path, interpreter) = ("/a/é.py".into(), "/a b/python".into());
            let code = Code { text: text.into(), line: 4, path, interpreter };
            self.console.add(code, self.now);
        }

        /// Checks a line with the cursor at its end after some time.
        fn look(
            &mut self,
            row: usize,
            line: &str,
            program: Option<&str>,
            after: Duration,
        ) -> String {
            self.now += after;
            let sight = Sight { before: line.into(), after: String::new(), row };
            match self.console.step(&sight, || program.map(str::to_owned), self.now) {
                Some(Step::Start(interpreter)) => format!("start: {interpreter}"),
                Some(Step::Type(text)) => text,
                Some(Step::Notice(text)) => format!("notice: {text}"),
                None => String::new(),
            }
        }
    }

    #[test]
    fn a_line_is_typed_at_the_prompt() {
        for prompt in [">>> ", "In [12]: "] {
            let mut test = Test::new();
            assert_eq!(test.look(0, prompt, PYTHON, PAUSE), "");
            test.add("a = 1");
            test.add("for a in b: c");
            assert_eq!(test.look(0, prompt, PYTHON, Duration::ZERO), "a = 1\r");
            // The terminal does not show the typed code yet, and then the code runs.
            assert_eq!(test.look(0, prompt, PYTHON, Duration::ZERO), "");
            assert_eq!(test.look(0, &format!("{prompt}a = 1"), PYTHON, PAUSE), "");
            assert_eq!(test.look(1, "", PYTHON, PAUSE), "");
            assert_eq!(test.look(1, prompt, PYTHON, Duration::ZERO), "for a in b: c\r\r");
            assert!(!test.console.is_waiting());
        }
    }

    #[test]
    fn a_shell_starts_the_interpreter_first() {
        let mut test = Test::new();
        test.add("a");
        assert_eq!(test.look(0, "$ x", None, PAUSE), "start: /a b/python");
        assert_eq!(test.look(1, "", None, PAUSE), "");
        assert_eq!(test.look(1, "", PYTHON, PAUSE), "");
        assert_eq!(test.look(2, ">>> ", PYTHON, PAUSE), "a\r");
        test.add("b");
        assert_eq!(test.look(3, "", None, PAUSE), "start: /a b/python");
        assert_eq!(
            test.look(3, "$ ", None, START),
            "notice: Python did not start, so the code did not run"
        );
        assert!(!test.console.is_waiting());
    }

    #[test]
    fn code_waits_for_a_busy_interpreter_but_not_for_its_next_start() {
        let mut test = Test::new();
        test.add("a");
        assert_eq!(test.look(0, "", PYTHON, PAUSE), "");
        assert_eq!(
            test.look(0, "", PYTHON, ECHO),
            "notice: Python is busy, and runs the code afterwards"
        );
        assert_eq!(test.look(0, "", PYTHON, START), "");
        assert_eq!(
            test.look(1, "$ ", None, PAUSE),
            "notice: Python ended, so the code did not run"
        );
        assert_eq!(test.look(1, "$ ", None, PAUSE), "");
    }

    #[test]
    fn code_is_not_typed_into_another_program_or_an_incomplete_line() {
        for (line, program, reason) in [
            ("a", "less", "less is running in the terminal"),
            (">>> f(", "python", "The line in the terminal is incomplete"),
            ("... ", "python", "The line in the terminal is incomplete"),
            ("   ...: ", "ipython", "The line in the terminal is incomplete"),
        ] {
            let mut test = Test::new();
            test.add("a");
            assert_eq!(test.look(0, line, Some(program), PAUSE), "", "{line}");
            let notice = test.look(0, line, Some(program), PATIENCE);
            assert_eq!(notice, format!("notice: {reason}, so the code did not run"));
        }
    }

    #[test]
    fn code_with_several_lines_is_written_to_a_file() {
        let mut test = Test::new();
        test.add("if a:\n\tb = \"é\\n\"");
        let line = test.look(0, ">>> ", PYTHON, PAUSE);
        let file = test.console.folder.as_ref().unwrap().path().join("code.py");
        assert_eq!(line, format!("exec(open({}).read())\r", literal(file.to_str().unwrap())));
        let script = fs::read_to_string(file).unwrap();
        assert!(
            script.contains(
                r#"parse("if a:\U0000000a\U00000009b = \U00000022\U000000e9\U0000005cn\U00000022")"#
            ),
            "{script}"
        );
        assert!(script.contains("increment_lineno(code, 4)") && script.is_ascii(), "{script}");
    }
}
