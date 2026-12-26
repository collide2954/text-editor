use text_editor_interface::path;

use crate::Files;

/// The maximum number of files whose start is read to find their format.
const MOST_FILES: usize = 100;
/// The size of the start of a file that shows its format, in bytes.
const START: u32 = 4096;

/// The format of a library.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Database,
    Xml,
    Ris,
}

/// A library in a folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    /// The name for the user, such as `Papers` or `Papers.xml`.
    pub name: String,
    /// The full path of the database or of the exported file.
    pub file: String,
    pub format: Format,
    /// The folder with the database and the attached files.
    pub data: Option<String>,
}

/// Returns the libraries in a folder, or in a folder such as `Papers.Data` itself. A library has a
/// file such as `Papers.enl`, and its folder has a copy of the same database. EndNote writes to the
/// copy first, so that one is better.
pub async fn find(files: &impl Files, folder: &str) -> Result<Vec<Found>, String> {
    let names = files.names(folder).await?;
    if let Some(file) = database(files, folder, &names).await {
        let name = stem(path::name(folder), ".data").unwrap_or(path::name(folder)).to_owned();
        let data = Some(folder.to_owned());
        return Ok(vec![Found { name, file, format: Format::Database, data }]);
    }
    let mut found: Vec<Found> = Vec::new();
    for name in &names {
        let Some(stem) = stem(name, ".data") else { continue };
        let data = path::join(folder, name);
        let names = files.names(&data).await.unwrap_or_default();
        // On Linux, two names can differ only in their capital letters.
        if found.iter().all(|other| other.name != stem)
            && let Some(file) = database(files, &data, &names).await
        {
            let (name, data) = (stem.to_owned(), Some(data));
            found.push(Found { name, file, format: Format::Database, data });
        }
    }
    let data = |stem: &str| {
        let name = names.iter().find(|name| self::stem(name, ".data") == Some(stem));
        name.map(|name| path::join(folder, name))
    };
    for name in &names {
        let Some(stem) = stem(name, ".enl") else { continue };
        if found.iter().all(|other| other.name != stem) {
            let (file, data) = (path::join(folder, name), data(stem));
            found.push(Found { name: stem.to_owned(), file, format: Format::Database, data });
        }
    }
    let exported = names.iter().filter_map(|name| {
        let stem = [".xml", ".ris", ".txt"].iter().find_map(|end| stem(name, end));
        stem.map(|stem| (name, stem))
    });
    for (name, stem) in exported.take(MOST_FILES) {
        let file = path::join(folder, name);
        let start = files.part(&file, 0, START).await.unwrap_or_default();
        let start = String::from_utf8_lossy(&start);
        let text = start.trim_start_matches('\u{feff}').trim_start();
        let format = if text.starts_with('<') && text.contains("<records>") {
            Format::Xml
        } else if text.starts_with("TY  -") {
            Format::Ris
        } else {
            continue;
        };
        if found.iter().all(|other| other.name != *name) {
            found.push(Found { name: name.clone(), file, format, data: data(stem) });
        }
    }
    if found.is_empty() {
        return Err(match names.iter().find(|name| stem(name, ".enlx").is_some()) {
            Some(name) => format!("{name} is a compressed library. Open it in EndNote first"),
            None => format!("{} does not contain an EndNote library", path::name(folder)),
        });
    }
    Ok(found)
}

/// Returns the database in a folder such as `Papers.Data`.
async fn database(files: &impl Files, data: &str, names: &[String]) -> Option<String> {
    let folder = names.iter().find(|name| name.eq_ignore_ascii_case("sdb"))?;
    let folder = path::join(data, folder);
    let names = files.names(&folder).await.ok()?;
    let name = names.iter().find(|name| name.eq_ignore_ascii_case("sdb.eni"))?;
    Some(path::join(&folder, name))
}

/// Returns a name without its end, which can have capital letters.
fn stem<'a>(name: &'a str, end: &str) -> Option<&'a str> {
    let (stem, own) = name.split_at_checked(name.len().checked_sub(end.len())?)?;
    (own.eq_ignore_ascii_case(end) && !stem.is_empty()).then_some(stem)
}
