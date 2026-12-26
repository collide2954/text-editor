use std::ops::Range;

use text_editor_interface::path;

/// A kind of file with cells.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    /// A Quarto document, whose cells are between fences.
    Quarto,
    /// A script, whose cells begin with `# %%`.
    Script,
}

impl Format {
    /// The format of a file with this name or path.
    pub fn of(name: &str) -> Option<Self> {
        match path::name(name).rsplit_once('.')? {
            ("", _) => None,
            (_, "qmd") => Some(Self::Quarto),
            (_, "py") => Some(Self::Script),
            _ => None,
        }
    }
}

/// A part of a file that Python runs as a unit. Lines are counted from 0.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cell {
    /// The lines of the cell, including its fences or its marker.
    pub lines: Range<usize>,
    /// The first line of the code.
    pub first: usize,
    /// The code without the common indentation.
    pub code: String,
    pub name: Option<String>,
    /// Whether a render runs the cell.
    pub is_on: bool,
}

/// Returns the Python cells of a file, in the order of its text.
pub fn cells(format: Format, text: &str) -> Vec<Cell> {
    let lines: Vec<&str> = text.lines().collect();
    match format {
        Format::Quarto => in_document(&lines),
        Format::Script => {
            let mut cells = in_script(&lines);
            // The cursor can be in the empty line after the last line break.
            if let Some(last) = cells.last_mut()
                && last.lines.end == lines.len()
                && text.ends_with('\n')
            {
                last.lines.end += 1;
            }
            cells
        }
    }
}

/// The part of a document that contains a line.
enum Around {
    Text,
    /// The YAML metadata between two lines with three dashes.
    Head,
    /// Code that does not run, or code in another language.
    Shown {
        ticks: usize,
    },
    Cell {
        ticks: usize,
        fence: usize,
    },
}

/// Finds the cells by the rules of Quarto. A cell needs a closing fence.
fn in_document(lines: &[&str]) -> Vec<Cell> {
    let mut cells = Vec::new();
    let mut around = Around::Text;
    for (index, line) in lines.iter().enumerate() {
        around = match around {
            Around::Text => match opening(line) {
                Some((ticks, "python")) => Around::Cell { ticks, fence: index },
                Some((ticks, _)) => Around::Shown { ticks },
                None if line.starts_with("```") => {
                    let word = line.split(' ').next().unwrap_or_default();
                    Around::Shown { ticks: word.matches('`').count() }
                }
                None if is_dashes(line) && !is_rule(lines, index) => Around::Head,
                None => Around::Text,
            },
            Around::Head if is_dashes(line) => Around::Text,
            Around::Shown { ticks } if closing(line) == Some(ticks) => Around::Text,
            Around::Cell { ticks, fence } if closing(line) == Some(ticks) => {
                cells.push(cell(lines, fence..index + 1, fence + 1..index, None));
                Around::Text
            }
            other => other,
        };
    }
    cells
}

/// Returns the length and the language of a fence that starts executable code, such as `{python}`.
fn opening(line: &str) -> Option<(usize, &str)> {
    let line = line.trim();
    let rest = line.trim_start_matches('`');
    let ticks = line.len() - rest.len();
    let inside = rest.trim_start().strip_prefix('{')?.strip_suffix('}')?;
    let is_part = |c: char| c.is_ascii_alphanumeric() || matches!(c, '=' | '.' | '_');
    let end = inside.find(|c| !is_part(c)).unwrap_or(inside.len());
    let (language, options) = inside.split_at(end);
    let is_language = language.starts_with(|c: char| c == '=' || c.is_ascii_alphabetic());
    let is_end = options.is_empty() || options.starts_with([' ', ',']);
    (ticks >= 3 && is_language && is_end).then_some((ticks, language))
}

/// Returns the length of a fence that can end code.
fn closing(line: &str) -> Option<usize> {
    let line = line.trim();
    (line.len() >= 3 && line.bytes().all(|byte| byte == b'`')).then_some(line.len())
}

fn is_dashes(line: &str) -> bool {
    line.trim_end() == "---"
}

/// Whether three dashes between empty lines are a horizontal rule.
fn is_rule(lines: &[&str], index: usize) -> bool {
    let is_empty = |line: Option<&&str>| line.is_some_and(|line| line.trim().is_empty());
    index > 0 && is_empty(lines.get(index - 1)) && is_empty(lines.get(index + 1))
}

fn in_script(lines: &[&str]) -> Vec<Cell> {
    let markers: Vec<_> = (0..lines.len()).filter(|&line| marker(lines[line]).is_some()).collect();
    let Some(&start) = markers.first() else { return Vec::new() };
    let is_code = |line: &&str| !line.trim().is_empty() && !line.trim_start().starts_with('#');
    let mut cells = Vec::new();
    if lines[..start].iter().any(is_code) {
        cells.push(cell(lines, 0..start, 0..start, None));
    }
    let ends = markers.iter().skip(1).copied().chain([lines.len()]);
    for (&start, end) in markers.iter().zip(ends) {
        let title = marker(lines[start]).unwrap_or_default();
        if title.starts_with("[markdown]") || title.starts_with("[raw]") {
            continue;
        }
        let name = Some(title.to_owned()).filter(|title| !title.is_empty());
        cells.push(cell(lines, start..end, start + 1..end, name));
    }
    cells
}

/// Returns the title after the marker that starts a cell of a script.
fn marker(line: &str) -> Option<&str> {
    line.strip_prefix('#')?.trim_start().strip_prefix("%%").map(str::trim)
}

fn cell(lines: &[&str], all: Range<usize>, inside: Range<usize>, name: Option<String>) -> Cell {
    let first = inside.start;
    let code = plain(&lines[inside]);
    let label = option(&code, "label").map(|label| label.trim_matches(['"', '\'']).to_owned());
    let is_on = option(&code, "eval") != Some("false");
    Cell { lines: all, first, name: label.or(name), is_on, code }
}

/// Returns the lines without the indentation of the first one, as Jupyter does.
fn plain(lines: &[&str]) -> String {
    let first = lines.iter().find(|line| !line.trim().is_empty()).copied().unwrap_or_default();
    let indentation = &first[..first.len() - first.trim_start().len()];
    let mut code = String::new();
    for line in lines {
        code.push_str(line.strip_prefix(indentation).unwrap_or_else(|| line.trim_start()));
        code.push('\n');
    }
    code
}

/// Returns the value of an option in the first lines of a cell, such as `#| label: one`.
fn option<'a>(code: &'a str, name: &str) -> Option<&'a str> {
    let mut options = code.lines().map_while(|line| line.strip_prefix("#|"));
    options.find_map(|option| {
        let (key, value) = option.split_once(':')?;
        (key.trim() == name).then_some(value.trim())
    })
}
