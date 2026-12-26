//! The part of a file that runs in the interpreter.

use std::ops::Range;

use text_editor_protocol::Problem;
use text_editor_text::Text;

/// Code from a file, without the blank lines around it and without its common indentation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Excerpt {
    pub text: String,
    /// The number of lines before the code in the file.
    pub line: usize,
}

/// The syntax of a language that decides which code can run.
#[derive(Clone, Copy, Debug)]
pub struct Syntax<'a> {
    /// The start of a line comment.
    pub comment: Option<&'a str>,
    /// The last character of a line before an indented block.
    pub block: Option<char>,
    /// The starts of a line that is incomplete without the next one.
    pub unfinished: &'a [String],
}

impl Syntax<'_> {
    /// Whether a line separates two cells, such as `# %%`.
    fn is_marker(self, line: &str) -> bool {
        let comment = self.comment.and_then(|comment| line.strip_prefix(comment));
        comment.is_some_and(|text| text.trim_start().starts_with("%%"))
    }

    fn is_code(self, line: &str) -> bool {
        let line = line.trim_start();
        !line.is_empty() && !self.comment.is_some_and(|comment| line.starts_with(comment))
    }

    /// Whether the code is only the first line of a block.
    fn is_part(self, code: &str) -> bool {
        let is_start = self.block.is_some_and(|block| code.ends_with(block))
            || self.unfinished.iter().any(|start| code.starts_with(start));
        is_start && !code.contains('\n')
    }
}

/// Returns the selected code. Without a selection, this is the cell at the cursor in a file with
/// lines such as `# %%`, or else the line at the cursor.
pub fn excerpt(
    text: &Text,
    selection: Range<usize>,
    syntax: Syntax<'_>,
) -> Result<Excerpt, Problem> {
    let (start, end) = (selection.start.min(text.len()), selection.end.min(text.len()));
    let line = text.place(start).line;
    let code = if start < end {
        let first = text.line_start(line);
        // The other lines keep their indentation, so the first line needs all of its own too.
        let is_indented = text.slice(first..start).trim().is_empty();
        dedent(&text.slice(if is_indented { first } else { start }..end), line)
    } else {
        let all = text.to_string();
        let lines: Vec<_> = all.lines().collect();
        let cell = cell(&lines, line, syntax);
        dedent(&lines[cell.clone()].join("\n"), cell.start)
    };
    if !code.text.lines().any(|line| syntax.is_code(line)) {
        return Err(Problem::NoCode);
    }
    if syntax.is_part(&code.text) { Err(Problem::PartOfCode) } else { Ok(code) }
}

/// Returns the lines of the cell that contains a line, or only this line in a file without cells.
fn cell(lines: &[&str], line: usize, syntax: Syntax<'_>) -> Range<usize> {
    let is_marker = |line: &&str| syntax.is_marker(line);
    if !lines.iter().any(is_marker) {
        return line.min(lines.len())..(line + 1).min(lines.len());
    }
    let next = (line + 1).min(lines.len());
    let start = lines[..next].iter().rposition(is_marker).map_or(0, |marker| marker + 1);
    let end = lines[next..].iter().position(is_marker).map_or(lines.len(), |count| next + count);
    start..end
}

/// Removes the blank lines around the code, and the indentation of its first line from every line.
fn dedent(code: &str, line: usize) -> Excerpt {
    let lines: Vec<_> = code.trim_end().lines().collect();
    let empty = lines.iter().take_while(|line| line.trim().is_empty()).count();
    let first = lines.get(empty).copied().unwrap_or_default();
    let indentation = &first[..first.len() - first.trim_start().len()];
    let lines = lines[empty..].iter().map(|line| line.strip_prefix(indentation).unwrap_or(line));
    Excerpt { text: lines.collect::<Vec<_>>().join("\n"), line: line + empty }
}

#[cfg(test)]
mod tests {
    use text_editor_plugin::Manifest;

    use super::*;

    /// Returns the code of a text with the selection between two bars, or with the cursor at one bar.
    fn chosen(text: &str) -> Result<String, Problem> {
        placed(text).map(|code| code.text)
    }

    fn placed(text: &str) -> Result<Excerpt, Problem> {
        let start = text.find('|').unwrap();
        let end = text.rfind('|').unwrap().saturating_sub(1).max(start);
        let text = text.replace('|', "");
        let count = |end: usize| text[..end].chars().count();
        let plugin =
            Manifest::read(include_str!("../../../plugins/languages/python/plugin.toml")).unwrap();
        let syntax = Syntax {
            comment: plugin.comment.as_deref(),
            block: plugin.block,
            unfinished: &plugin.interpreter.unwrap().unfinished,
        };
        excerpt(&Text::from(text.as_str()), count(start)..count(end), syntax)
    }

    #[test]
    fn a_language_without_line_comments_has_no_cells() {
        let syntax = Syntax { comment: None, block: None, unfinished: &[] };
        let text = Text::from("# %%\na:\nb");
        assert_eq!(excerpt(&text, 5..5, syntax), Ok(Excerpt { text: "a:".into(), line: 1 }));
        assert_eq!(excerpt(&text, 0..0, syntax), Ok(Excerpt { text: "# %%".into(), line: 0 }));
    }

    #[test]
    fn a_line_runs_alone_and_without_its_indentation() {
        assert_eq!(chosen("a = 1\n    b =| 'é'  \nc"), Ok("b = 'é'".into()));
        assert_eq!(chosen("a\nb|"), Ok("b".into()));
        for nothing in ["|", "a\n|", "a\n  |\n", "# a|\nb"] {
            assert_eq!(chosen(nothing), Err(Problem::NoCode), "{nothing}");
        }
    }

    #[test]
    fn a_selection_keeps_the_indentation_inside_it() {
        assert_eq!(chosen("a = |b + c|"), Ok("b + c".into()));
        let text = "def f():\n    |if a:\n        b\n\n    c\n|d";
        assert_eq!(chosen(text), Ok("if a:\n    b\n\nc".into()));
        assert_eq!(chosen("é|\n    a = '''\nb'''\n|"), Ok("a = '''\nb'''".into()));
        assert_eq!(chosen("|\n  \n|a"), Err(Problem::NoCode));
    }

    #[test]
    fn a_cell_runs_as_a_whole() {
        let text = "a\n# %% one\nb\n\nif c:\n    d\n\n#%% two\ne\n";
        let at = |place: usize| chosen(&format!("{}|{}", &text[..place], &text[place..]));
        assert_eq!(at(0), Ok("a".into()));
        for place in [text.find('%').unwrap(), text.find('b').unwrap(), text.find('d').unwrap()] {
            assert_eq!(at(place), Ok("b\n\nif c:\n    d".into()));
        }
        assert_eq!(at(text.len()), Ok("e".into()));
        assert_eq!(chosen("a = '# %%'\nb|"), Ok("b".into()));
        assert_eq!(chosen("# %% [markdown]\n# a|\n# %%\nb"), Err(Problem::NoCode));
    }

    #[test]
    fn the_code_has_the_number_of_lines_before_it() {
        for (text, line) in [("a\n|b", 1), ("a|\n\n b|", 2), ("a\n# %%\n\nb\nc|", 3), ("a|", 0)] {
            assert_eq!(placed(text).unwrap().line, line, "{text}");
        }
    }

    #[test]
    fn the_first_line_of_a_block_does_not_run_alone() {
        for start in ["    def f():|", "@cache|", "|if a:|\n    b"] {
            assert_eq!(chosen(start), Err(Problem::PartOfCode), "{start}");
        }
        assert_eq!(chosen("|if a: b|"), Ok("if a: b".into()));
    }
}
