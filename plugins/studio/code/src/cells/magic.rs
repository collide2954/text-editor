//! The commands of `IPython`, such as `%%time` in the first line of a cell.

use std::borrow::Cow;

/// The first line of a cell that is not empty and not an option of Quarto.
pub struct First<'a> {
    pub line: &'a str,
    /// The number of lines before it.
    pub above: usize,
    /// The code after it.
    pub rest: &'a str,
}

impl<'a> First<'a> {
    /// Returns the first line of a cell if it is a magic for the whole cell.
    pub fn magic(code: &'a str) -> Option<Self> {
        let mut rest = code;
        for above in 0.. {
            let (line, after) = rest.split_once('\n').unwrap_or((rest, ""));
            if line.starts_with("%%") {
                return Some(Self { line, above, rest: after });
            }
            let is_skipped = line.trim().is_empty() || line.starts_with("#|");
            if !is_skipped || after.is_empty() {
                break;
            }
            rest = after;
        }
        None
    }

    pub fn name(&self) -> &'a str {
        split(&self.line[2..]).0
    }

    /// The text after the name.
    pub fn text(&self) -> &'a str {
        split(&self.line[2..]).1
    }

    /// Whether the magic runs the cell as Python.
    pub fn is_python(&self) -> bool {
        matches!(self.name(), "capture" | "prun" | "time" | "timeit")
    }
}

/// Returns the code of a cell in the form that `IPython` runs.
///
/// Quarto allows options above a magic, but `IPython` needs the magic in the first line. Comments
/// replace the lines above it, so that an error has the line number of the text.
pub fn runnable(code: &str) -> Cow<'_, str> {
    match First::magic(code) {
        Some(first) if first.above > 0 => {
            let above =
                if first.is_python() { "#\n".repeat(first.above + 1) } else { String::new() };
            Cow::Owned(format!("{}\n{above}{}", first.line, first.rest))
        }
        _ => Cow::Borrowed(code),
    }
}

/// Splits a line after its first word.
pub fn split(line: &str) -> (&str, &str) {
    let line = line.trim_start();
    let (word, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
    (word, rest.trim_start())
}

/// The code of a magic that measures its time.
pub struct Timed<'a> {
    pub code: &'a str,
    /// The name that gets the measured time.
    pub result: Option<&'a str>,
    /// Whether the code has its own scope.
    pub is_apart: bool,
}

impl<'a> Timed<'a> {
    /// Removes the options from the text of a magic. Returns `None` if the magic does not measure
    /// time.
    pub fn new(magic: &str, text: &'a str) -> Option<Self> {
        // The options with a value, and the ones without.
        let (with, without) = match magic {
            "time" => ("", ""),
            "timeit" => ("nrpv", "tcqo"),
            "prun" => ("DlsT", "rq"),
            _ => return None,
        };
        let is_apart = magic == "timeit";
        let mut timed = Self { code: text.trim_start(), result: None, is_apart };
        while let Some(option) = timed.code.strip_prefix('-') {
            let (word, mut rest) = split(option);
            let end = word.find(|letter| !without.contains(letter)).unwrap_or(word.len());
            let (_, last) = word.split_at(end);
            if let Some(letter) = last.chars().next()
                && !last.starts_with('-')
            {
                if !with.contains(letter) {
                    break;
                }
                let mut value = &last[1..];
                if value.is_empty() {
                    (value, rest) = split(rest);
                }
                if letter == 'v' {
                    timed.result = Some(value);
                }
            }
            timed.code = rest;
        }
        Some(timed)
    }
}

/// Returns the names after `--out` and `--err` of a magic for another program.
pub fn stored(text: &str) -> impl Iterator<Item = &str> {
    let mut words = text.split([' ', '=']);
    std::iter::from_fn(move || {
        words.find(|word| matches!(*word, "--out" | "--err" | "--proc"))?;
        words.next()
    })
}

/// Returns the expressions in the text of a command, such as `{a + 1}` and `$a`. Each is an f-string,
/// because it can contain a format.
pub fn expressions(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find(['{', '$']) {
        let sign = &rest[start..=start];
        let after = &rest[start + 1..];
        // A sign twice is the sign itself.
        let is_double = after.starts_with(sign);
        let end = match sign {
            "$" => {
                let after = after.trim_start_matches('$');
                let is_part = |letter: char| letter.is_alphanumeric() || letter == '_';
                rest.len() - after.trim_start_matches(is_part).len()
            }
            _ if is_double => start + 2,
            _ => start + 1 + closing(after).unwrap_or_default(),
        };
        let expression = &rest[start + 1..end];
        if !is_double && !expression.is_empty() {
            found.push(format!("f'''{{{expression}}}'''"));
        }
        rest = &rest[end..];
    }
    found
}

/// Returns the place of the bracket that closes the text.
fn closing(text: &str) -> Option<usize> {
    let mut depth = 0_usize;
    text.char_indices().find_map(|(place, letter)| {
        match letter {
            '{' => depth += 1,
            '}' if depth == 0 => return Some(place),
            '}' => depth -= 1,
            _ => {}
        }
        None
    })
}
