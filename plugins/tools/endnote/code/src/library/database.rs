use std::collections::HashMap;

use super::{Content, Field, Reference, State};
use crate::Files;
use crate::sqlite::{Database, Fault, Value};

/// The names of the table with the references. Older libraries have the second one.
const TABLES: [&str; 2] = ["refs", "enl_refs"];

/// Reads the references outside the trash.
pub async fn read(files: &impl Files, file: &str) -> Result<(Vec<Reference>, State), Fault> {
    let mut database = Database::open(files, file).await?;
    let table = TABLES.iter().find_map(|name| database.table(name));
    let table = table.ok_or(Fault::Unknown("it does not have a table with references"))?;
    let (fields, columns): (Vec<_>, Vec<_>) = Field::columns().unzip();
    let columns = [&["id", "trash_state", "reference_type"], &*columns].concat();
    let mut content = Content::default();
    let mut places = HashMap::new();
    let mut problem = None;
    let work = database.rows(&table, &columns, |_, row| {
        if number(&row[1]) != 0 {
            return Ok(());
        }
        let id = number(&row[0]);
        let kind = kind(number(&row[2]));
        let mut reference = Reference { number: id.to_string(), kind, ..Reference::default() };
        for (field, value) in fields.iter().zip(&row[3..]) {
            match value {
                Value::Text(text) => reference.add(*field, text),
                Value::Integer(number) => reference.add(*field, &number.to_string()),
                _ => {}
            }
        }
        places.insert(id, content.references.len());
        content.add(reference).map_err(|reason| {
            problem = Some(reason);
            Fault::Other
        })
    });
    work.await.map_err(|fault| problem.take().map_or(fault, Fault::Unreadable))?;
    // The type 1 is an attached file. A picture of a figure has another one.
    if let Some(table) = database.table("file_res") {
        let columns = ["refs_id", "file_path", "file_type"];
        let work = database.rows(&table, &columns, |_, row| {
            let place = places.get(&number(&row[0])).filter(|_| number(&row[2]) == 1);
            let reference = place.and_then(|place| content.references.get_mut(*place));
            if let (Some(reference), Value::Text(file)) = (reference, &row[1]) {
                reference.attach(file);
            }
            Ok(())
        });
        work.await?;
    }
    let has_newest = database.has_newest();
    Ok((content.references, State { is_whole: database.is_unchanged().await, has_newest }))
}

fn number(value: &Value) -> i64 {
    match value {
        Value::Integer(number) => *number,
        Value::Text(text) => text.trim().parse().unwrap_or(0),
        _ => 0,
    }
}

/// Returns the name of a type of references. The numbers are not documented, and these are the ones
/// that open source readers have found in real libraries.
fn kind(number: i64) -> String {
    let name = match number {
        0 => "Journal Article",
        1 => "Book",
        2 => "Thesis",
        3 => "Conference Proceedings",
        4 => "Personal Communication",
        6 => "Computer Program",
        7 => "Book Section",
        9 => "Edited Book",
        10 => "Report",
        16 => "Web Page",
        31 => "Generic",
        33 => "Conference Paper",
        34 => "Unpublished Work",
        38 => "Ancient Text",
        _ => return format!("Type {number}"),
    };
    name.into()
}
