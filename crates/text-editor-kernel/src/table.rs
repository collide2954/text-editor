/// More columns than this can't belong to one cell. HTML has the same limit.
const WIDEST: usize = 1000;

/// A table as pandas and polars write it in HTML.
///
/// Each line of the head and each row has the same length.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Table {
    /// The lines of the head. Polars writes the types of the columns into the second one.
    pub heads: Vec<Vec<String>>,
    pub rows: Vec<Vec<String>>,
    /// How many columns at the left are labels and not data.
    pub labels: usize,
    /// What the library says about the size of the whole table.
    pub note: String,
}

/// Finds the tables of a page.
pub fn tables(html: &str) -> Vec<Table> {
    let mut reader = Reader::default();
    let mut rest = html;
    while let Some(piece) = next(&mut rest) {
        match piece {
            Piece::Text(text) => reader.text(&decode(text)),
            Piece::Tag { name, rest, is_end } => {
                reader.tag(&name.to_ascii_lowercase(), rest, is_end);
            }
        }
    }
    reader.finish();
    reader.done
}

#[derive(Default)]
struct Reader {
    done: Vec<Table>,
    draft: Option<Draft>,
    /// How many tables are open. A table inside a cell is part of its text.
    depth: usize,
    /// What stands above the next table.
    note: String,
}

#[derive(Default)]
struct Draft {
    table: Table,
    is_head: bool,
    row: Vec<Cell>,
    cell: Option<Open>,
    /// For each column, the cell of a row above that reaches down to here.
    above: Vec<Above>,
    /// How many labels each row has at its left.
    labels: Vec<usize>,
}

struct Cell {
    text: String,
    is_label: bool,
}

struct Open {
    text: String,
    is_label: bool,
    columns: usize,
    rows: usize,
}

#[derive(Clone, Default)]
struct Above {
    rows: usize,
    is_label: bool,
}

impl Reader {
    fn text(&mut self, text: &str) {
        if let Some(draft) = &mut self.draft {
            if let Some(cell) = &mut draft.cell {
                cell.text.push_str(text);
            }
        } else if text.starts_with("shape: (") {
            text.trim_end().clone_into(&mut self.note);
        } else if text.contains(" rows × ")
            && let Some(table) = self.done.last_mut()
        {
            text.trim().clone_into(&mut table.note);
        }
    }

    fn tag(&mut self, name: &str, rest: &str, is_end: bool) {
        if name == "table" {
            self.depth = if is_end { self.depth.saturating_sub(1) } else { self.depth + 1 };
            match (self.depth, is_end) {
                (0, _) => self.finish(),
                (1, false) => self.draft = Some(Draft::default()),
                _ => self.text(" "),
            }
            return;
        }
        let Some(draft) = &mut self.draft else { return };
        match name {
            "br" | "p" | "div" | "li" => self.text(" "),
            "tr" | "td" | "th" if self.depth > 1 => self.text(" "),
            "thead" | "tbody" | "tfoot" if self.depth == 1 => {
                draft.close_row();
                draft.is_head = name == "thead" && !is_end;
            }
            "tr" => draft.close_row(),
            "td" | "th" => {
                draft.close_cell();
                if !is_end {
                    let span = |name| span(rest, name).clamp(1, WIDEST);
                    draft.cell = Some(Open {
                        text: String::new(),
                        is_label: name == "th",
                        columns: span("colspan"),
                        rows: span("rowspan"),
                    });
                }
            }
            _ => {}
        }
    }

    fn finish(&mut self) {
        self.depth = 0;
        if let Some(table) = self.draft.take().and_then(Draft::finish) {
            self.done.push(Table { note: std::mem::take(&mut self.note), ..table });
        }
    }
}

impl Draft {
    fn close_cell(&mut self) {
        let Some(open) = self.cell.take() else { return };
        while self.reach_down() {}
        let mut text = open.text.split_ascii_whitespace().collect::<Vec<_>>().join(" ");
        for _ in 0..open.columns {
            let column = self.row.len();
            if self.above.len() <= column {
                self.above.resize(column + 1, Above::default());
            }
            self.above[column] = Above { rows: open.rows - 1, is_label: open.is_label };
            self.row.push(Cell { text: std::mem::take(&mut text), is_label: open.is_label });
        }
    }

    /// Fills the next column if a cell of a row above reaches down to it.
    fn reach_down(&mut self) -> bool {
        match self.above.get_mut(self.row.len()) {
            Some(above) if above.rows > 0 => {
                above.rows -= 1;
                self.row.push(Cell { text: String::new(), is_label: above.is_label });
                true
            }
            _ => false,
        }
    }

    fn close_row(&mut self) {
        self.close_cell();
        if self.row.is_empty() {
            return;
        }
        while self.row.len() < self.above.len() {
            if !self.reach_down() {
                self.row.push(Cell { text: String::new(), is_label: false });
            }
        }
        let row = std::mem::take(&mut self.row);
        if self.is_head {
            self.table.heads.push(row.into_iter().map(|cell| cell.text).collect());
        } else {
            self.labels.push(row.iter().take_while(|cell| cell.is_label).count());
            self.table.rows.push(row.into_iter().map(|cell| cell.text).collect());
        }
    }

    fn finish(mut self) -> Option<Table> {
        self.close_row();
        let mut table = self.table;
        let lines = || table.heads.iter().chain(&table.rows);
        let width = lines().map(Vec::len).max()?;
        for line in table.heads.iter_mut().chain(&mut table.rows) {
            line.resize(width, String::new());
        }
        table.labels = self.labels.into_iter().min().unwrap_or(0);
        Some(table)
    }
}

enum Piece<'a> {
    Text(&'a str),
    Tag { name: &'a str, rest: &'a str, is_end: bool },
}

/// Takes the next piece of a page, and leaves out comments, styles and scripts.
fn next<'a>(page: &mut &'a str) -> Option<Piece<'a>> {
    loop {
        let text = *page;
        if text.is_empty() {
            return None;
        }
        if let Some(comment) = text.strip_prefix("<!--") {
            *page = comment.split_once("-->").map_or("", |(_, rest)| rest);
            continue;
        }
        let inner = text.strip_prefix("</").or_else(|| text.strip_prefix('<'));
        let Some(inner) = inner.filter(|inner| inner.starts_with(is_tag)) else {
            // A `<` at the start is no tag, so it is text too.
            let end = text.match_indices('<').map(|(at, _)| at).find(|&at| at > 0);
            let end = end.unwrap_or(text.len());
            let (piece, rest) = text.split_at(end);
            *page = rest;
            return Some(Piece::Text(piece));
        };
        let (tag, rest) = inner.split_at(tag_end(inner));
        *page = rest.get(1..).unwrap_or_default();
        let end = tag.find(|letter: char| letter.is_ascii_whitespace() || letter == '/');
        let (name, rest) = tag.split_at(end.unwrap_or(tag.len()));
        let is_end = text.starts_with("</");
        if !is_end && ["style", "script"].iter().any(|hidden| name.eq_ignore_ascii_case(hidden)) {
            *page = skip(page, name);
        }
        return Some(Piece::Tag { name, rest, is_end });
    }
}

const fn is_tag(letter: char) -> bool {
    letter.is_ascii_alphabetic() || matches!(letter, '!' | '?')
}

/// Finds the `>` that ends a tag. A value in quotes can have one too.
fn tag_end(tag: &str) -> usize {
    let (mut quote, mut last) = (None, ' ');
    for (at, letter) in tag.char_indices() {
        if quote.is_some() {
            quote = quote.filter(|&open| open != letter);
        } else if letter == '>' {
            return at;
        } else if matches!(letter, '"' | '\'') && last == '=' {
            quote = Some(letter);
        }
        if !letter.is_ascii_whitespace() {
            last = letter;
        }
    }
    tag.len()
}

/// Leaves out the text up to the end of an element.
fn skip<'a>(text: &'a str, name: &str) -> &'a str {
    let end = format!("</{name}");
    let mut parts = text.as_bytes().windows(end.len());
    let at = parts.position(|part| part.eq_ignore_ascii_case(end.as_bytes()));
    at.map_or("", |at| &text[at..])
}

/// Reads a number such as the one in `colspan="2"`.
fn span(rest: &str, name: &str) -> usize {
    let value = rest.split_once(name).and_then(|(_, rest)| rest.trim_start().strip_prefix('='));
    let value = value.unwrap_or_default().trim_start().trim_start_matches(['"', '\'']);
    let end = value.find(|letter: char| !letter.is_ascii_digit()).unwrap_or(value.len());
    match &value[..end] {
        "" => 1,
        digits => digits.parse().unwrap_or(WIDEST),
    }
}

/// Puts the characters in the place of names such as `&lt;`.
fn decode(text: &str) -> String {
    let mut parts = text.split('&');
    let mut decoded = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        let known = part.split_once(';').and_then(|(name, rest)| Some((character(name)?, rest)));
        if let Some((letter, rest)) = known {
            decoded.push(letter);
            decoded.push_str(rest);
        } else {
            decoded.push('&');
            decoded.push_str(part);
        }
    }
    decoded
}

fn character(name: &str) -> Option<char> {
    Some(match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => '\u{a0}',
        "hellip" => '…',
        "times" => '×',
        _ => {
            let number = name.strip_prefix('#')?;
            let number = match number.strip_prefix(['x', 'X']) {
                Some(number) => u32::from_str_radix(number, 16),
                None => number.parse(),
            };
            char::from_u32(number.ok()?)?
        }
    })
}
