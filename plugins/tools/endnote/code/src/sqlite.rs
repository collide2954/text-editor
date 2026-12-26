//! A reader for the tables of an SQLite database, after <https://www.sqlite.org/fileformat2.html>.
//!
//! It never writes and never locks the file, so a program that has the database open does not notice it.
//! [`Database::is_unchanged`] tells whether the program has written in the meantime.

mod journal;
mod pager;
mod record;
mod schema;

use std::collections::HashSet;
use std::fmt;

use crate::Files;
use pager::Pager;
pub use pager::stamp;
pub use record::Value;
use record::{Record, varint};
use schema::Table;

/// The maximum size of a row in bytes.
const LARGEST_ROW: usize = 16 * 1024 * 1024;
/// The maximum number of tables and indexes.
const MOST_TABLES: usize = 10_000;
/// The first bytes of a database.
const START: &[u8; 16] = b"SQLite format 3\0";
/// The size of the header of a database in bytes.
const HEADER: usize = 100;

/// The reason why a database cannot be read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fault {
    /// The file is not a database.
    Other,
    /// The system did not return the content. The reason is for the user.
    Unreadable(String),
    /// The content does not follow the format.
    Damaged(&'static str),
    /// The database needs a part of the format that this reader does not have.
    Unknown(&'static str),
}

impl fmt::Display for Fault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Other => f.write_str("It is not an SQLite database"),
            Self::Unreadable(reason) => f.write_str(reason),
            Self::Damaged(reason) => write!(f, "The database is damaged: {reason}"),
            Self::Unknown(reason) => write!(f, "The database cannot be read: {reason}"),
        }
    }
}

type Result<T> = std::result::Result<T, Fault>;

/// The encoding of all texts of a database.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Encoding {
    Utf8,
    Utf16Le,
    Utf16Be,
}

/// Returns the number at a position, or an error at the end of the data.
fn number<const N: usize>(data: &[u8], at: usize) -> Result<[u8; N]> {
    let bytes = at.checked_add(N).and_then(|end| data.get(at..end));
    bytes.and_then(|bytes| bytes.try_into().ok()).ok_or(Fault::Damaged("a page is too short"))
}

fn short(data: &[u8], at: usize) -> Result<usize> {
    number(data, at).map(u16::from_be_bytes).map(usize::from)
}

fn long(data: &[u8], at: usize) -> Result<u32> {
    number(data, at).map(u32::from_be_bytes)
}

/// An open database.
pub struct Database<'a, F> {
    pager: Pager<'a, F>,
    encoding: Encoding,
    tables: Vec<Table>,
}

impl<'a, F: Files> Database<'a, F> {
    /// Opens the database in a file.
    pub async fn open(files: &'a F, path: &str) -> Result<Self> {
        let pager = Pager::open(files, path).await?;
        let encoding = match long(pager.header(), 56)? {
            // A database without a table does not have an encoding yet.
            0 | 1 => Encoding::Utf8,
            2 => Encoding::Utf16Le,
            3 => Encoding::Utf16Be,
            _ => return Err(Fault::Damaged("the encoding does not exist")),
        };
        let mut database = Self { pager, encoding, tables: Vec::new() };
        let list = Table::list();
        let mut tables = Vec::new();
        let mut count = 0;
        database
            .rows(&list, &["type", "name", "rootpage", "sql"], |_, row| {
                count += 1;
                if count > MOST_TABLES {
                    return Err(Fault::Damaged("there are too many tables"));
                }
                if let [
                    Value::Text(kind),
                    Value::Text(name),
                    Value::Integer(root),
                    Value::Text(sql),
                ] = row
                    && kind == "table"
                {
                    // A virtual table does not have a page.
                    let root = u32::try_from(*root).unwrap_or(0);
                    tables.push(Table { name: name.clone(), root, sql: sql.clone() });
                }
                Ok(())
            })
            .await?;
        database.tables = tables;
        Ok(database)
    }

    /// Whether the newest changes of another program are a part of what this reads.
    pub fn has_newest(&self) -> bool {
        self.pager.has_newest()
    }

    /// Whether no other program has written since the start.
    pub async fn is_unchanged(&self) -> bool {
        self.pager.is_unchanged().await
    }

    /// Returns the table with a name, in lowercase or uppercase.
    pub fn table(&self, name: &str) -> Option<Table> {
        self.tables.iter().find(|table| table.name.eq_ignore_ascii_case(name)).cloned()
    }

    /// Reads some columns of all rows in the order of their numbers. A column that the table does not
    /// have is [`Value::Null`].
    pub async fn rows(
        &mut self,
        table: &Table,
        columns: &[&str],
        mut each: impl FnMut(i64, &[Value]) -> Result<()>,
    ) -> Result<()> {
        let layout = table.layout()?;
        let places: Vec<_> = columns.iter().map(|name| layout.place(name)).collect();
        let (mut waiting, mut seen) = (vec![table.root], HashSet::new());
        while let Some(root) = waiting.pop() {
            if !seen.insert(root) {
                return Err(Fault::Damaged("two pages have the same child"));
            }
            let page = self.pager.page(root).await?;
            // The first page starts with the header of the database.
            let start = if root == 1 { HEADER } else { 0 };
            let count = short(&page, start + 3)?;
            match page.get(start) {
                Some(0x05) => {
                    waiting.push(long(&page, start + 8)?);
                    for index in (0..count).rev() {
                        let cell = short(&page, start + 12 + 2 * index)?;
                        waiting.push(long(&page, cell)?);
                    }
                    if waiting.len() > self.pager.count() {
                        return Err(Fault::Damaged("a table has too many pages"));
                    }
                }
                Some(0x0d) => {
                    for index in 0..count {
                        let cell = short(&page, start + 8 + 2 * index)?;
                        let (row, payload) = self.payload(&page, cell).await?;
                        let record = Record::read(&payload, self.encoding)?;
                        let values = places.iter().map(|place| match place {
                            Some(place) if layout.is_row_number(*place) => Ok(Value::Integer(row)),
                            Some(place) => record.value(*place),
                            None => Ok(Value::Null),
                        });
                        each(row, &values.collect::<Result<Vec<_>>>()?)?;
                    }
                }
                _ => return Err(Fault::Damaged("a page of a table has another type")),
            }
        }
        Ok(())
    }

    /// Returns the number and the content of the row in a cell of a leaf. The rest of a large row is in
    /// other pages.
    async fn payload(&mut self, page: &[u8], cell: usize) -> Result<(i64, Vec<u8>)> {
        let (size, cell) = varint(page, cell)?;
        let (row, cell) = varint(page, cell)?;
        let size = usize::try_from(size).ok().filter(|size| *size <= LARGEST_ROW);
        let size = size.ok_or(Fault::Damaged("a row is too large"))?;
        let usable = self.pager.usable();
        let most = usable - 35;
        let local = if size <= most {
            size
        } else {
            let least = (usable - 12) * 32 / 255 - 23;
            let own = least + (size - least) % (usable - 4);
            if own <= most { own } else { least }
        };
        let end = cell + local;
        let start = page.get(cell..end).ok_or(Fault::Damaged("a row is not in its page"))?;
        let mut content = start.to_vec();
        if local < size {
            let mut next = long(page, end)?;
            // Each page adds content, so a circle ends too.
            while content.len() < size {
                let page = self.pager.page(next).await?;
                let count = (size - content.len()).min(usable - 4);
                content.extend_from_slice(&page[4..4 + count]);
                next = long(&page, 0)?;
            }
        }
        Ok((row, content))
    }
}

impl<F> fmt::Debug for Database<'_, F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Database").field("tables", &self.tables).finish_non_exhaustive()
    }
}
