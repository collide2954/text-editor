use std::ops::Range;

use text_editor_plugin::PositionFormat;
use text_editor_protocol::{Grid, Run};

use crate::screen::length;

/// A position in a file in the output of the terminal, such as `a_test.go:7:3`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    pub row: usize,
    pub cells: Range<usize>,
    pub path: String,
    /// The line and the column, both counted from 1.
    pub line: usize,
    pub column: usize,
}

/// Top-level domains that are not extensions of text files. Many others are, such as `rs`, `py` and
/// `sh`, so a name with one of those counts as a file.
const DOMAINS: [&str; 16] = [
    "ai", "app", "cloud", "co", "com", "de", "dev", "edu", "eu", "fr", "gov", "internal", "io",
    "local", "net", "uk",
];

/// Returns the links in a terminal, from top to bottom. `formats` has the positions in the errors of
/// languages that do not use `file:line`.
pub fn links(grid: &Grid, formats: &[PositionFormat]) -> Vec<Link> {
    let rows = grid.rows.iter().enumerate();
    rows.flat_map(|(row, runs)| find(row, &letters(runs), formats)).collect()
}

/// Returns the links in a string. Their `cells` are positions in the string, and their `row` is 0.
pub fn links_in(text: &str, formats: &[PositionFormat]) -> Vec<Link> {
    let mut end = 0;
    let lines = text.split('\n').flat_map(|line| {
        let start = end;
        end += line.chars().count() + 1;
        let has_format = formats.iter().any(|format| line.contains(&format.before));
        if !line.contains(':') && !has_format {
            return Vec::new();
        }
        find(0, &line.chars().zip(start..).collect::<Vec<_>>(), formats)
    });
    lines.collect()
}

fn find(row: usize, letters: &[(char, usize)], formats: &[PositionFormat]) -> Vec<Link> {
    if let Some(link) = formats.iter().find_map(|format| read_format(row, letters, format)) {
        return vec![link];
    }
    let words = letters.split(|(letter, _)| ends_word(*letter));
    words.filter_map(|word| read(row, word)).collect()
}

/// Returns the characters of a row with their cells, and a space for each gap.
fn letters(runs: &[Run]) -> Vec<(char, usize)> {
    let mut letters = Vec::new();
    let mut end = 0;
    for run in runs {
        let mut cell = usize::from(run.cell);
        if cell > end {
            letters.push((' ', end));
        }
        for letter in run.text.chars() {
            letters.push((letter, cell));
            cell += length(letter.encode_utf8(&mut [0; 4]));
        }
        end = cell;
    }
    letters
}

fn ends_word(letter: char) -> bool {
    letter.is_whitespace() || "\"'`()[]{}<>,;=|".contains(letter)
}

/// Parses a path with a line and an optional column. Other text can follow, such as a colon and a
/// message.
fn read(row: usize, word: &[(char, usize)]) -> Option<Link> {
    let text: String = word.iter().map(|(letter, _)| letter).collect();
    let mut colons = text.match_indices(':');
    let (path, line, rest) = colons.find_map(|(colon, _)| {
        let (line, rest) = number(&text[colon + 1..])?;
        Some((&text[..colon], line, rest))
    })?;
    if !names_file(path) || is_host(path, line) {
        return None;
    }
    let column = rest.strip_prefix(':').and_then(number);
    let (column, rest) = column.unwrap_or((1, rest));
    let count = text[..text.len() - rest.len()].chars().count();
    let cells = word.first()?.1..word.get(count - 1)?.1 + 1;
    Some(Link { row, cells, path: path.to_owned(), line, column })
}

/// Parses the path and the line in an error of a language, such as a traceback of Python.
fn read_format(row: usize, letters: &[(char, usize)], format: &PositionFormat) -> Option<Link> {
    let text: String = letters.iter().map(|(letter, _)| letter).collect();
    let (before, rest) = text.split_once(&format.before)?;
    let (path, line) = rest.split_once(&format.between)?;
    let (line, rest) = number(line)?;
    if !rest.starts_with(&format.after) || !names_file(path) {
        return None;
    }
    let start = before.chars().count() + format.before.len();
    let end = letters.len() - rest.chars().count();
    let cells = letters.get(start)?.1..letters.get(end - 1)?.1 + 1;
    Some(Link { row, cells, path: path.to_owned(), line, column: 1 })
}

/// Parses a number of at least 1 at the start of a string, and returns it with the rest. Returns
/// `None` if a letter follows directly.
fn number(text: &str) -> Option<(usize, &str)> {
    let digits = text.bytes().take_while(u8::is_ascii_digit).count();
    let (number, rest) = text.split_at(digits);
    let number = number.parse().ok().filter(|number| *number > 0)?;
    (!rest.starts_with(char::is_alphanumeric)).then_some((number, rest))
}

/// Whether a name with a number is a host with a port, such as `example.com:443`, and not a file
/// with a line. A path with a folder is always a file, and so is a hidden file. `org` is also the
/// extension of Emacs notes, so it counts as a domain only before the ports of HTTP and HTTPS.
fn is_host(path: &str, number: usize) -> bool {
    let Some((_, extension)) = path.rsplit_once('.') else { return false };
    let extension = extension.to_ascii_lowercase();
    !path.contains(['/', '\\'])
        && !path.starts_with('.')
        && (DOMAINS.contains(&extension.as_str())
            || extension == "org" && [80, 443].contains(&number))
}

/// Whether a path ends with a file name and an extension. This excludes times, IP addresses, URLs
/// and hosts such as `localhost`.
fn names_file(path: &str) -> bool {
    let name = path.rsplit(['/', '\\']).next().unwrap_or_default();
    let Some((name, extension)) = name.rsplit_once('.') else { return false };
    !name.is_empty()
        && extension.starts_with(|first: char| first.is_ascii_alphabetic())
        && extension.chars().all(|c| c.is_ascii_alphanumeric())
        && !path.contains("://")
}

#[cfg(test)]
mod tests {
    use text_editor_protocol::Hue;

    use super::*;

    /// The positions in the errors of Python and R.
    fn formats() -> [PositionFormat; 2] {
        ["File \"{file}\", line {line}", "(from {file}#{line})"]
            .map(|format| format.to_owned().try_into().unwrap())
    }

    fn run(cell: u16, text: &str) -> Run {
        let width = u16::try_from(length(text)).unwrap();
        let (fore, back) = (Hue::Text, Hue::Page);
        Run { cell, text: text.into(), width, fore, back, is_bold: false }
    }

    fn found(line: &str) -> Vec<(Range<usize>, String, usize, usize)> {
        let grid = Grid { rows: vec![Vec::new(), vec![run(0, line)]], ..Grid::default() };
        let links = links(&grid, &formats()).into_iter();
        links
            .map(|link| {
                assert_eq!(link.row, 1);
                (link.cells, link.path, link.line, link.column)
            })
            .collect()
    }

    #[test]
    fn programs_name_the_lines_of_files() {
        for (line, cells, path, number, column) in [
            ("    a_test.go:7: wrong", 4..15, "a_test.go", 7, 1),
            ("./a.go:3:15: undefined: x", 0..11, "./a.go", 3, 15),
            ("vet: ./a.go:3:5: x", 5..15, "./a.go", 3, 5),
            ("/w/a-b/c.go:12 +0x1d", 0..14, "/w/a-b/c.go", 12, 1),
            ("  --> src/lib.rs:3:5", 6..20, "src/lib.rs", 3, 5),
            ("test_a.py:12: AssertionError", 0..12, "test_a.py", 12, 1),
            (r"C:\w\a.go:2:1: x", 0..13, r"C:\w\a.go", 2, 1),
            ("(a.go:2)", 1..7, "a.go", 2, 1),
            ("日本.go:2", 0..9, "日本.go", 2, 1),
            ("main.rs:12", 0..10, "main.rs", 12, 1),
            ("Cargo.toml:3", 0..12, "Cargo.toml", 3, 1),
            ("run.sh:443", 0..10, "run.sh", 443, 1),
            ("Makefile.in:8", 0..13, "Makefile.in", 8, 1),
            ("notes.org:12: x", 0..12, "notes.org", 12, 1),
            (".env.local:4", 0..12, ".env.local", 4, 1),
            ("./example.com:3", 0..15, "./example.com", 3, 1),
            ("github.com/a/b.go:9", 0..19, "github.com/a/b.go", 9, 1),
            ("  File \"/w/a b/é.py\", line 12, in c:1", 8..29, "/w/a b/é.py", 12, 1),
            ("  File \"a.py\", line 3", 8..21, "a.py", 3, 1),
            ("Error in f() (from a b.R#12) : c", 19..27, "a b.R", 12, 1),
        ] {
            assert_eq!(found(line), [(cells, path.to_owned(), number, column)], "{line}");
        }
        assert_eq!(found("a.go:1 b.go:2").len(), 2);
        let grid = Grid { rows: vec![vec![run(0, "File \"a.py\", line 3")]], ..Grid::default() };
        assert_eq!(links(&grid, &[]), [], "no plugin has the format");
    }

    #[test]
    fn other_numbers_are_no_links() {
        for line in [
            "",
            "12:30:45",
            "127.0.0.1:80",
            "localhost:8080",
            "http://a.com:80/b",
            "a.go",
            "a.go:",
            "a.go:0",
            "a.go:1x",
            "a.go:99999999999999999999999",
            ".go:1",
            "ok  example.com/a 0.002s",
            "example.com:443",
            "dial tcp: lookup api.example.org:443: no such host",
            "Example.COM:80",
            "printer.local:631",
            "www.example.de:8080",
            "  File \"<python-input-0>\", line 1, in <module>",
            "  File \"a.py\", line",
            "(from a.R#12",
        ] {
            assert_eq!(found(line), [], "{line}");
        }
    }

    #[test]
    fn the_links_of_a_text_have_their_positions() {
        let text = "a b.rs:1\né\n  File \"c.py\", line 2\nd.go:3";
        let links =
            links_in(text, &formats()).into_iter().map(|link| (link.row, link.cells, link.path));
        let expected = [(2..8, "b.rs"), (19..32, "c.py"), (33..39, "d.go")];
        assert!(links.eq(expected.map(|(cells, path)| (0, cells, path.to_owned()))));
    }

    #[test]
    fn a_link_can_have_several_colors_but_no_gap() {
        let links = |runs: Vec<Run>| links(&Grid { rows: vec![runs], ..Grid::default() }, &[]);
        let link = links(vec![run(2, "a.go"), run(6, ":7")]).pop().unwrap();
        assert_eq!((link.path.as_str(), link.cells), ("a.go", 2..8));
        assert_eq!(links(vec![run(2, "a.go"), run(7, ":7")]), []);
    }
}
