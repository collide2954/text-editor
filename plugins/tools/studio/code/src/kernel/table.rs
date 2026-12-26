/// Maximum number of columns that a cell can span, as in HTML.
const WIDEST: usize = 1000;
/// Maximum number of cells in all tables of a page. A short tag can span many of them.
const MOST: usize = 500_000;

/// A table from the HTML of pandas or polars.
///
/// All rows of the header and of the body have the same length.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Table {
    /// The rows of the header. In a table of polars, the second one has the types of the columns.
    pub heads: Vec<Vec<String>>,
    pub rows: Vec<Vec<String>>,
    /// The number of columns on the left with labels instead of data.
    pub labels: usize,
    /// The size of the whole table, as text from the library.
    pub note: String,
}

impl Table {
    /// Returns about how many bytes the table needs.
    pub fn weight(&self) -> usize {
        let words = self.heads.iter().chain(&self.rows).flatten();
        words.map(|word| size_of::<String>() + word.len()).sum()
    }
}

/// Finds the tables in HTML. If they have too many cells, it returns none of them.
pub fn tables(html: &str) -> Vec<Table> {
    let mut reader = Reader::default();
    let mut rest = html;
    while let Some(piece) = next(&mut rest) {
        if reader.is_full() {
            return Vec::new();
        }
        match piece {
            Piece::Text(text) => reader.text(&decode(text)),
            Piece::Tag { name, rest, is_end } => {
                reader.tag(&name.to_ascii_lowercase(), rest, is_end);
            }
        }
    }
    reader.finish();
    if reader.is_full() { Vec::new() } else { reader.done }
}

#[derive(Default)]
struct Reader {
    done: Vec<Table>,
    draft: Option<Draft>,
    /// The nesting depth of tables. A table in a cell is part of the text of the cell.
    depth: usize,
    /// The text above the next table.
    note: String,
    /// The number of cells of the finished tables.
    count: usize,
}

#[derive(Default)]
struct Draft {
    table: Table,
    is_head: bool,
    row: Vec<Cell>,
    cell: Option<Open>,
    /// For each column, the cell of an earlier row that spans the current one.
    above: Vec<Above>,
    /// The number of labels on the left of each row.
    labels: Vec<usize>,
    /// The number of cells, with the ones that the shorter rows need to be as long as the others.
    count: usize,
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
    /// Whether the tables have too many cells. A draft then does not grow any more.
    fn is_full(&self) -> bool {
        self.count + self.draft.as_ref().map_or(0, |draft| draft.count) > MOST
    }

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
        // Many small tables need memory, too.
        self.count += 1;
        let Some(mut draft) = self.draft.take() else { return };
        draft.close_row();
        self.count += draft.count;
        if let Some(table) = draft.finish() {
            self.done.push(Table { note: std::mem::take(&mut self.note), ..table });
        }
    }
}

impl Draft {
    fn close_cell(&mut self) {
        let Some(open) = self.cell.take() else { return };
        while self.reach_down() {}
        if !self.has_room(self.row.len() + open.columns) {
            return;
        }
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

    /// Updates the number of cells for a row with this length, and returns whether they are not too
    /// many.
    fn has_room(&mut self, length: usize) -> bool {
        let rows = self.table.heads.len() + self.table.rows.len() + 1;
        self.count = self.count.max(rows * length.max(self.above.len()));
        self.count <= MOST
    }

    /// Fills the next column if a cell of an earlier row spans it.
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
        if self.row.is_empty() || !self.has_room(self.row.len()) {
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

    fn finish(self) -> Option<Table> {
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

/// Returns the next piece of the HTML, and skips comments, styles and scripts.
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
            // A `<` at the start is text here, because no tag follows it.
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

/// Finds the `>` that ends a tag. A quoted value can also contain one.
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

/// Skips the text up to the end tag of an element.
fn skip<'a>(text: &'a str, name: &str) -> &'a str {
    let end = format!("</{name}");
    let mut parts = text.as_bytes().windows(end.len());
    let at = parts.position(|part| part.eq_ignore_ascii_case(end.as_bytes()));
    at.map_or("", |at| &text[at..])
}

/// Parses a number such as the one in `colspan="2"`.
fn span(rest: &str, name: &str) -> usize {
    let value = rest.split_once(name).and_then(|(_, rest)| rest.trim_start().strip_prefix('='));
    let value = value.unwrap_or_default().trim_start().trim_start_matches(['"', '\'']);
    let end = value.find(|letter: char| !letter.is_ascii_digit()).unwrap_or(value.len());
    match &value[..end] {
        "" => 1,
        digits => digits.parse().unwrap_or(WIDEST),
    }
}

/// Replaces character references such as `&lt;`.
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
