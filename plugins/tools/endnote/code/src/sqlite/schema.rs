use super::{Fault, Result};

/// A table of a database.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Table {
    pub name: String,
    /// The number of its first page.
    pub root: u32,
    /// The statement that has created it.
    pub sql: String,
}

/// The columns of a table in the order of the values in a row.
#[derive(Debug, PartialEq, Eq)]
pub struct Layout {
    names: Vec<String>,
    /// The column with the number of the row, which is not a value of the row.
    row_number: Option<usize>,
}

impl Layout {
    /// Returns the index of a column.
    pub fn place(&self, name: &str) -> Option<usize> {
        self.names.iter().position(|own| own.eq_ignore_ascii_case(name))
    }

    pub fn is_row_number(&self, column: usize) -> bool {
        self.row_number == Some(column)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Token {
    Word(String),
    /// A name in quotes, which is never a keyword.
    Quoted(String),
    Sign(char),
}

impl Token {
    fn is(&self, keyword: &str) -> bool {
        matches!(self, Self::Word(word) if word.eq_ignore_ascii_case(keyword))
    }

    fn name(&self) -> Option<&str> {
        match self {
            Self::Word(name) | Self::Quoted(name) => Some(name),
            Self::Sign(_) => None,
        }
    }
}

impl Table {
    /// Returns the table with all other tables.
    pub fn list() -> Self {
        let sql = "CREATE TABLE sqlite_schema(type, name, tbl_name, rootpage, sql)";
        Self { name: "sqlite_schema".into(), root: 1, sql: sql.into() }
    }

    pub fn layout(&self) -> Result<Layout> {
        let tokens = tokens(&self.sql);
        let mut depth = 0;
        let mut parts = vec![Vec::new()];
        let start = tokens.iter().position(|token| *token == Token::Sign('('));
        let start = start.ok_or(Fault::Damaged("a table lacks its columns"))?;
        let mut rest = tokens[start + 1..].iter();
        for token in rest.by_ref() {
            match token {
                Token::Sign('(') => depth += 1,
                Token::Sign(')') if depth == 0 => break,
                Token::Sign(')') => depth -= 1,
                Token::Sign(',') if depth == 0 => {
                    parts.push(Vec::new());
                    continue;
                }
                _ => {}
            }
            if let Some(part) = parts.last_mut() {
                part.push(token.clone());
            }
        }
        if rest.any(|token| token.is("without")) {
            return Err(Fault::Unknown("a table does not number its rows"));
        }
        let mut layout = Layout { names: Vec::new(), row_number: None };
        for part in &parts {
            let Some((first, rest)) = part.split_first() else { continue };
            let is_constraint = ["constraint", "primary", "unique", "check", "foreign"];
            if is_constraint.iter().any(|keyword| first.is(keyword)) {
                continue;
            }
            // The rows do not have the value of such a column.
            if rest.iter().any(|token| token.is("as")) {
                return Err(Fault::Unknown("a table has a computed column"));
            }
            let is_key = matches!(rest, [kind, primary, key, after @ ..]
                if kind.is("integer") && primary.is("primary") && key.is("key")
                    && !after.first().is_some_and(|token| token.is("desc")));
            if is_key {
                layout.row_number = Some(layout.names.len());
            }
            layout.names.push(first.name().unwrap_or_default().to_owned());
        }
        Ok(layout)
    }
}

/// Splits a statement, and leaves out its comments.
fn tokens(sql: &str) -> Vec<Token> {
    let mut tokens = Vec::new();
    let mut rest = sql;
    while let Some(first) = rest.chars().next() {
        let end = |mark: &str| rest.find(mark).map_or(rest.len(), |end| end + mark.len());
        let length = match first {
            _ if rest.starts_with("--") => end("\n"),
            _ if rest.starts_with("/*") => end("*/"),
            '"' | '`' | '\'' | '[' => {
                let last = if first == '[' { ']' } else { first };
                let (name, length) = quoted(&rest[1..], last);
                tokens.push(Token::Quoted(name));
                length + 1
            }
            _ if is_letter(first) => {
                let length = rest.find(|one| !is_letter(one)).unwrap_or(rest.len());
                tokens.push(Token::Word(rest[..length].to_owned()));
                length
            }
            _ => {
                if !first.is_whitespace() {
                    tokens.push(Token::Sign(first));
                }
                first.len_utf8()
            }
        };
        rest = &rest[length..];
    }
    tokens
}

fn is_letter(one: char) -> bool {
    one.is_alphanumeric() || one == '_' || one == '$'
}

/// Returns the name before a quote, and the length with the quote. Two quotes stand for one.
fn quoted(text: &str, last: char) -> (String, usize) {
    let (mut name, mut letters) = (String::new(), text.char_indices().peekable());
    while let Some((at, letter)) = letters.next() {
        if letter == last && letters.next_if(|(_, next)| *next == last).is_none() {
            return (name, at + 1);
        }
        name.push(letter);
    }
    (name, text.len())
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn layout(sql: &str) -> Result<Layout> {
        Table { name: "t".into(), root: 2, sql: sql.into() }.layout()
    }

    #[test]
    fn the_columns_come_from_the_statement() {
        let layout = layout(
            "CREATE TABLE \"a(b\"(id INTEGER PRIMARY KEY AUTOINCREMENT, -- one, two\n\
             [the title] TEXT NOT NULL DEFAULT \"a,b\" COLLATE x, 'primary' DECIMAL(10,2) CHECK(a > (1)),\n\
             /* , */ `a``b`, year, PRIMARY KEY (year), CONSTRAINT c UNIQUE(year))",
        )
        .unwrap();
        assert_eq!(layout.names, ["id", "the title", "primary", "a`b", "year"]);
        assert!(layout.is_row_number(0) && !layout.is_row_number(1));
        assert_eq!((layout.place("YEAR"), layout.place("abc")), (Some(4), None));
    }

    #[test]
    fn a_table_with_another_format_is_refused() {
        for sql in [
            "CREATE TABLE t(a PRIMARY KEY) WITHOUT ROWID",
            "CREATE TABLE t(a, b GENERATED ALWAYS AS (a))",
            "CREATE TABLE t",
            "",
        ] {
            layout(sql).unwrap_err();
        }
        assert_eq!(layout("CREATE TABLE t(a INT PRIMARY KEY)").unwrap().row_number, None);
        assert_eq!(layout("CREATE TABLE t(a INTEGER PRIMARY KEY DESC)").unwrap().row_number, None);
    }

    proptest! {
        #[test]
        fn no_statement_stops_the_reader(sql in "[ -~\\n\u{e9}]{0,80}", part in "[(),'\"\\[`/*-]{0,20}") {
            let _ = layout(&format!("CREATE TABLE t({sql}{part}"));
            let _ = layout(&sql);
        }
    }
}
