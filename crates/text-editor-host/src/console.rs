use std::collections::VecDeque;
use std::fmt::Write as _;
use std::fs;
use std::io;
use std::time::{Duration, Instant};

use tempfile::TempDir;

use crate::code::Code;

/// The pause between two looks at the program in the terminal.
pub const PAUSE: Duration = Duration::from_millis(200);
/// How long the prompt before some code can stay on the screen after the code was typed.
const ECHO: Duration = Duration::from_secs(1);
/// How long a line that looks wrong for code can stay before the code is given up.
const PATIENCE: Duration = Duration::from_secs(2);
/// How long the programs can run that a shell starts for itself.
const SHELL: Duration = Duration::from_secs(10);
/// How long the shell and Python can need until the first prompt.
const START: Duration = Duration::from_secs(20);

/// The words that start a block. An empty line ends it.
const BLOCKS: [&str; 8] = ["async", "class", "def", "for", "if", "try", "while", "with"];

/// Code to run, with what it takes for it.
#[derive(Clone, Debug)]
pub struct Order {
    pub code: Code,
    /// The path of its file, for the errors.
    pub path: String,
    /// The Python to start when none runs.
    pub python: String,
}

/// The line with the cursor in a terminal.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Sight {
    pub before: String,
    pub after: String,
    /// The number of lines above it since the start of the terminal.
    pub row: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Place {
    /// Python waits for code.
    Prompt,
    /// Python waits for the rest of some code.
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

/// What the terminal does for some code.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    Type(String),
    Tell(String),
}

/// Hands code to the Python in a terminal, piece by piece, as if the user typed it.
#[derive(Debug)]
pub struct Console {
    /// Each with the time of its call.
    orders: VecDeque<(Order, Instant)>,
    /// When the terminal started.
    start: Instant,
    /// When this has typed the name of Python into the shell.
    starting: Option<Instant>,
    /// Whether Python was there for the code that waits. When it ends, the code is lost.
    has_python: bool,
    /// Whether the user knows that the code waits.
    is_told: bool,
    /// Since when the line has the start of other code.
    unfinished: Option<Instant>,
    /// Where and when the last code was typed.
    typed: Option<(usize, Instant)>,
    looked: Option<Instant>,
    /// The folder for code that is longer than a line.
    folder: Option<TempDir>,
}

impl Console {
    pub const fn new(start: Instant) -> Self {
        Self {
            orders: VecDeque::new(),
            start,
            starting: None,
            has_python: false,
            is_told: false,
            unfinished: None,
            typed: None,
            looked: None,
            folder: None,
        }
    }

    pub fn add(&mut self, order: Order, now: Instant) {
        self.orders.push_back((order, now));
        self.looked = None;
    }

    pub fn is_waiting(&self) -> bool {
        !self.orders.is_empty()
    }

    /// Looks whether the first code can go now. The program is the one besides the shell.
    pub fn step(
        &mut self,
        sight: &Sight,
        program: impl FnOnce() -> Option<String>,
        now: Instant,
    ) -> Option<Step> {
        let asked = self.orders.front()?.1;
        let place = sight.place();
        let is_since = |then: Instant, limit| now.duration_since(then) >= limit;
        if place == Place::Prompt {
            // It can still be the prompt of the last code.
            if self.typed.is_some_and(|(row, then)| row == sight.row && !is_since(then, ECHO)) {
                return None;
            }
        } else if self.looked.is_some_and(|then| !is_since(then, PAUSE)) {
            return None;
        }
        self.looked = Some(now);
        if place != Place::Unfinished {
            self.unfinished = None;
        }
        let Some(program) = program() else {
            return match self.starting {
                _ if self.has_python => Some(self.give_up("Python has ended")),
                Some(then) if is_since(then, START) => Some(self.give_up("Python did not start")),
                Some(_) => None,
                // The shell shows its first prompt soon.
                None if *sight == Sight::default() && !is_since(self.start, PATIENCE) => None,
                None => {
                    self.starting = Some(now);
                    let python = &self.orders.front()?.0.python;
                    let clear = if sight.before.is_empty() { "" } else { CLEAR };
                    Some(Step::Type(format!("{clear}{}\r", quoted(python))))
                }
            };
        };
        match place {
            Place::Prompt => {
                let (order, _) = self.orders.pop_front()?;
                self.typed = Some((sight.row, now));
                self.starting = None;
                self.has_python = self.is_waiting();
                self.is_told = false;
                Some(
                    self.line(&order)
                        .map_or_else(|error| Step::Tell(error.to_string()), Step::Type),
                )
            }
            Place::Unfinished => {
                let then = *self.unfinished.get_or_insert(now);
                let is_late = is_since(then, PATIENCE);
                is_late.then(|| self.give_up("The line in the terminal is not finished"))
            }
            Place::Other if is_python(&program) => {
                self.has_python = true;
                match self.starting {
                    Some(then) if is_since(then, START) => {
                        Some(self.give_up("Python shows no prompt"))
                    }
                    None if !self.is_told && is_since(asked, ECHO) => {
                        self.is_told = true;
                        Some(Step::Tell("Python is busy. The code runs after that".into()))
                    }
                    _ => None,
                }
            }
            Place::Other => {
                let is_late = is_since(asked, PATIENCE) && is_since(self.start, SHELL);
                is_late.then(|| self.give_up(&format!("{program} runs in the terminal")))
            }
        }
    }

    fn give_up(&mut self, reason: &str) -> Step {
        self.orders.clear();
        self.starting = None;
        self.has_python = false;
        self.is_told = false;
        self.unfinished = None;
        Step::Tell(format!("{reason}, so the code did not run"))
    }

    /// The line that runs some code. A tab would complete a name, and the prompt of Python takes
    /// one statement, so all other code goes through a file.
    fn line(&mut self, order: &Order) -> io::Result<String> {
        let text = &order.code.text;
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
        fs::write(&file, script(order))?;
        Ok(format!("exec(open({}).read())\r", literal(&file.display().to_string())))
    }
}

/// Runs code in the names of the prompt, shows the value of its last line as the prompt does, and
/// gives errors the lines of the file. It leaves no name of its own. All of it is ASCII, since the
/// computer decides how Python reads a file.
fn script(Order { code, path, .. }: &Order) -> String {
    format!(
        r#"(lambda ast, names, path, code: (
    ast.increment_lineno(code, {}),
    exec(compile(ast.Module(code.body[:-1], []), path, "exec"), names),
    exec(compile(ast.Interactive(code.body[-1:]), path, "single"), names),
))(__import__("ast"), globals(), {}, __import__("ast").parse({}))
"#,
        code.line,
        literal(path),
        literal(&code.text)
    )
}

/// A text as Python writes it in ASCII.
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

/// The keys that delete the line in a shell: to its end, and then all before the cursor.
const CLEAR: &str = if cfg!(windows) { "\u{1b}[F\u{1b}[1;5H" } else { "\u{5}\u{15}" };

/// The path of a program as a shell reads it.
fn quoted(path: &str) -> String {
    let signs = if cfg!(windows) { "\\:/._-" } else { "/._-+" };
    if path.chars().all(|c| c.is_alphanumeric() || signs.contains(c)) {
        path.into()
    } else if cfg!(windows) {
        format!("\"{path}\"")
    } else {
        format!("'{}'", path.replace('\'', "'\\''"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PYTHON: Option<&str> = Some("python3.14");

    /// A console at a time that only the test moves.
    struct Test {
        console: Console,
        now: Instant,
    }

    impl Test {
        fn new() -> Self {
            let now = Instant::now();
            Self { console: Console::new(now), now: now + SHELL }
        }

        fn add(&mut self, text: &str) {
            let code = Code { text: text.into(), line: 4 };
            let (path, python) = ("/a/é.py".into(), "/a b/python".into());
            self.console.add(Order { code, path, python }, self.now);
        }

        /// Looks at a line with the cursor at its end after some time.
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
                Some(Step::Type(text)) => text,
                Some(Step::Tell(text)) => format!("told: {text}"),
                None => String::new(),
            }
        }
    }

    #[test]
    fn a_line_goes_to_a_python_that_waits() {
        for prompt in [">>> ", "In [12]: "] {
            let mut test = Test::new();
            assert_eq!(test.look(0, prompt, PYTHON, PAUSE), "");
            test.add("a = 1");
            test.add("for a in b: c");
            assert_eq!(test.look(0, prompt, PYTHON, Duration::ZERO), "a = 1\r");
            // The echo is not there yet, and then the code runs.
            assert_eq!(test.look(0, prompt, PYTHON, Duration::ZERO), "");
            assert_eq!(test.look(0, &format!("{prompt}a = 1"), PYTHON, PAUSE), "");
            assert_eq!(test.look(1, "", PYTHON, PAUSE), "");
            assert_eq!(test.look(1, prompt, PYTHON, Duration::ZERO), "for a in b: c\r\r");
            assert!(!test.console.is_waiting());
        }
    }

    #[test]
    fn a_shell_starts_python_first() {
        let mut test = Test::new();
        test.add("a");
        let name = if cfg!(windows) { "\"/a b/python\"" } else { "'/a b/python'" };
        assert_eq!(test.look(0, "$ x", None, PAUSE), format!("{CLEAR}{name}\r"));
        assert_eq!(test.look(1, "", None, PAUSE), "");
        assert_eq!(test.look(1, "", PYTHON, PAUSE), "");
        assert_eq!(test.look(2, ">>> ", PYTHON, PAUSE), "a\r");
        test.add("b");
        assert_eq!(test.look(3, "", None, PAUSE), format!("{name}\r"));
        assert_eq!(
            test.look(3, "$ ", None, START),
            "told: Python did not start, so the code did not run"
        );
        assert!(!test.console.is_waiting());
    }

    #[test]
    fn code_waits_for_a_busy_python_and_not_for_its_next_start() {
        let mut test = Test::new();
        test.add("a");
        assert_eq!(test.look(0, "", PYTHON, PAUSE), "");
        assert_eq!(
            test.look(0, "", PYTHON, ECHO),
            "told: Python is busy. The code runs after that"
        );
        assert_eq!(test.look(0, "", PYTHON, START), "");
        assert_eq!(
            test.look(1, "$ ", None, PAUSE),
            "told: Python has ended, so the code did not run"
        );
        assert_eq!(test.look(1, "$ ", None, PAUSE), "");
    }

    #[test]
    fn code_goes_to_no_other_program_and_into_no_other_code() {
        for (line, program, reason) in [
            ("a", "less", "less runs in the terminal"),
            (">>> f(", "python", "The line in the terminal is not finished"),
            ("... ", "python", "The line in the terminal is not finished"),
            ("   ...: ", "ipython", "The line in the terminal is not finished"),
        ] {
            let mut test = Test::new();
            test.add("a");
            assert_eq!(test.look(0, line, Some(program), PAUSE), "", "{line}");
            let told = test.look(0, line, Some(program), PATIENCE);
            assert_eq!(told, format!("told: {reason}, so the code did not run"));
        }
    }

    #[test]
    fn a_new_shell_has_time_for_itself() {
        let mut test = Test::new();
        test.now -= SHELL;
        test.add("a");
        assert_eq!(test.look(0, "", None, PAUSE), "");
        assert_eq!(test.look(0, "", Some("mise"), PATIENCE), "");
        assert_eq!(
            test.look(0, "", None, PAUSE),
            "'/a b/python'\r".replace('\'', if cfg!(windows) { "\"" } else { "'" })
        );
    }

    #[test]
    fn longer_code_goes_through_a_file() {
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
