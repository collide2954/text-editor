//! A listing of a folder with a few files.

use text_editor_protocol::{Answer, Folder, Item, ItemKind};
use text_editor_window::Row;

use super::Session;

/// Noon on 9 September 2001, which is the same day in most places.
pub const OLD: i64 = 1_000_036_800;

pub fn item(name: &str, kind: ItemKind, size: u64, days: i64) -> Item {
    let mode = if kind == ItemKind::Folder { "drwxr-xr-x" } else { "-rw-r--r--" };
    let changed = Some(OLD + days * 86_400);
    let (owner, group) = ("me".into(), "us".into());
    Item { name: name.into(), kind, mode: mode.into(), links: 1, owner, group, size, changed }
}

pub fn file(name: &str, size: u64, days: i64) -> Item {
    item(name, ItemKind::File, size, days)
}

pub fn folder(name: &str) -> Item {
    item(name, ItemKind::Folder, 0, 0)
}

pub fn listed(path: &str, items: Vec<Item>) -> Answer {
    Answer::Folder(Folder { path: path.into(), items })
}

pub fn items() -> Vec<Item> {
    vec![file("b10.rs", 2048, 2), folder("src"), file("b9.rs", 5, 1), file("a.rs", 700, 3)]
}

/// The listing of `/home/work`.
pub fn listing() -> Session {
    let mut session = Session::new();
    show(&mut session, "/home/work", items());
    session
}

pub fn show(session: &mut Session, path: &str, items: Vec<Item>) {
    let effects = session.editor.open(path);
    session.take(effects);
    session.answer(Ok(listed(path, items)));
}

/// A row as one text, with its parts in their cells.
pub fn line(row: &Row) -> String {
    let mut line = String::new();
    for piece in &row.pieces {
        assert!(line.chars().count() <= piece.cell, "{row:?}");
        line = format!("{line:0$}{1}", piece.cell, piece.text);
    }
    line
}

pub fn lines(session: &mut Session) -> Vec<String> {
    session.editor.screen(20, 60).rows.iter().map(line).collect()
}

/// The names in the listing with their indentation.
pub fn names(session: &mut Session) -> Vec<String> {
    session.text().lines().skip(1).map(str::to_owned).collect()
}

/// The line of the text with the cursor.
pub fn here(session: &Session) -> String {
    let document = session.editor.document();
    let line = document.text().place(document.selections().primary().head).line;
    document.text().line(line).unwrap()
}
