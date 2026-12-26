//! The files that EndNote exports: XML, and the text format RIS.

use quick_xml::Reader;
use quick_xml::escape::resolve_predefined_entity;
use quick_xml::events::Event;
use text_editor_interface::path;

use super::{Content, Field, Reference};
use crate::Files;

/// The size of each read in bytes.
const CHUNK: u32 = 1024 * 1024;
/// The size of the start and of the end that show a change of a file, in bytes.
const ENDS: u32 = 64 * 1024;
/// The maximum size of one reference in bytes.
const LARGEST_RECORD: usize = 16 * 1024 * 1024;
/// The maximum number of elements around an element.
const DEEPEST: usize = 64;

/// A format with one record for each reference.
#[derive(Clone, Copy)]
pub struct Records {
    /// The end of each record.
    end: &'static [u8],
    /// Reads a record, or returns `None` if it is damaged. The text can start before the record.
    read: fn(&str) -> Option<Reference>,
}

pub const XML: Records = Records { end: b"</record>", read: read_xml };
pub const RIS: Records = Records { end: b"\nER  -", read: |text| Some(read_ris(text)) };

/// Reads the references of a file. The second part of the result is a note about damaged records.
pub async fn read(
    files: &impl Files,
    file: &str,
    format: Records,
) -> Result<(Vec<Reference>, Option<String>), String> {
    let mut content = Content::default();
    let (mut at, mut damaged) = (0, 0);
    let mut buffer: Vec<u8> = Vec::new();
    let mut take = |record: &[u8]| {
        match (format.read)(&decode(record)) {
            Some(reference) if reference.values.is_empty() => {}
            Some(reference) => content.add(reference)?,
            None => damaged += 1,
        }
        Ok::<_, String>(())
    };
    loop {
        let new = files.part(file, at, CHUNK).await?;
        let is_end = new.is_empty();
        at += new.len() as u64;
        // The end of a record can be in two parts.
        let mut searched = buffer.len().saturating_sub(format.end.len());
        buffer.extend(new);
        let mut start = 0;
        while let Some(found) = position(&buffer[searched..], format.end) {
            let end = searched + found + format.end.len();
            take(&buffer[start..end])?;
            (start, searched) = (end, end);
        }
        buffer.drain(..start);
        if is_end {
            take(&buffer)?;
            break;
        }
        if buffer.len() > LARGEST_RECORD {
            return Err(format!("{} has a reference that is too large", path::name(file)));
        }
    }
    let note = (damaged > 0).then(|| {
        let noun = if damaged == 1 { "reference is" } else { "references are" };
        format!("{damaged} {noun} damaged and not in the list")
    });
    Ok((content.references, note))
}

/// Returns the start and the end of a file with its size. A new export changes one of them.
pub async fn stamp(files: &impl Files, file: &str) -> Result<Vec<Vec<u8>>, String> {
    let is_in = async |at: u64| files.part(file, at, 1).await.map(|byte| !byte.is_empty());
    let (mut size, mut after) = (0, 1);
    while is_in(after - 1).await? {
        (size, after) = (after, after.saturating_mul(2));
    }
    // The size is at least `size`, and less than `after`.
    while after - size > 1 {
        let middle = size.midpoint(after);
        if is_in(middle - 1).await? {
            size = middle;
        } else {
            after = middle;
        }
    }
    let start = files.part(file, 0, ENDS).await?;
    let end = files.part(file, size.saturating_sub(ENDS.into()), ENDS).await?;
    Ok(vec![size.to_be_bytes().into(), start, end])
}

fn position(bytes: &[u8], part: &[u8]) -> Option<usize> {
    bytes.windows(part.len()).position(|window| window == part)
}

/// Returns the text of a record. A record that is not UTF-8 is in the encoding of Western Europe.
fn decode(record: &[u8]) -> String {
    match std::str::from_utf8(record) {
        Ok(text) => text.to_owned(),
        Err(_) => record.iter().map(|byte| char::from(*byte)).collect(),
    }
}

/// Returns the reference of an element `record`.
fn read_xml(text: &str) -> Option<Reference> {
    let mut reader = Reader::from_str(text);
    let config = reader.config_mut();
    // The text starts and ends in the middle of the file.
    config.check_end_names = false;
    config.allow_unmatched_ends = true;
    config.expand_empty_elements = true;
    let mut reference = Reference::default();
    let mut parents: Vec<String> = Vec::new();
    let mut value = String::new();
    // The name of the journal, which some references have only there.
    let mut journal = String::new();
    loop {
        match reader.read_event().ok()? {
            Event::Start(element) => {
                let name = String::from_utf8_lossy(element.name().as_ref()).into_owned();
                if name == "ref-type" {
                    let kind = element.try_get_attribute("name").ok()?;
                    let kind = kind.map(|kind| String::from_utf8_lossy(&kind.value).into_owned());
                    reference.kind = kind.unwrap_or_default();
                }
                // The text of a value is in elements for its style.
                if name != "style" {
                    value.clear();
                }
                parents.push(name);
                if parents.len() > DEEPEST {
                    return None;
                }
            }
            Event::End(_) => {
                let Some(name) = parents.pop() else { continue };
                let parent = parents.last().map_or("", String::as_str);
                match (parent, &*name) {
                    (_, "style") => continue,
                    ("record", "rec-number") => value.trim().clone_into(&mut reference.number),
                    ("pdf-urls", "url") => reference.attach(&value),
                    ("periodical", "full-title") => journal.clone_from(&value),
                    _ => {
                        if let Some(field) = Field::of_element(parent, &name) {
                            reference.add(field, &value);
                        }
                    }
                }
                value.clear();
            }
            Event::Text(text) => value.push_str(&text.decode().ok()?),
            Event::CData(text) => value.push_str(&text.decode().ok()?),
            Event::GeneralRef(entity) => {
                if let Some(letter) = entity.resolve_char_ref().ok()? {
                    value.push(letter);
                } else if let Some(text) = resolve_predefined_entity(&entity.decode().ok()?) {
                    value.push_str(text);
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    if reference.get(Field::Journal).is_empty() {
        reference.add(Field::Journal, &journal);
    }
    Some(reference)
}

/// Returns the reference of an RIS record. A line without a tag continues the value before it.
fn read_ris(text: &str) -> Reference {
    let mut reference = Reference::default();
    let mut last = String::new();
    let mut value = String::new();
    let mut end_page = String::new();
    let mut finish = |tag: &str, value: &str| match tag {
        "" | "ER" => {}
        "TY" => reference.kind = ris_kind(value.trim()).into(),
        "ID" => value.trim().clone_into(&mut reference.number),
        "EP" => value.trim().clone_into(&mut end_page),
        "L1" => reference.attach(value),
        // The day follows the year after a slash.
        "PY" | "Y1" => {
            let year = value.split('/').next().unwrap_or_default();
            reference.add(Field::Year, year);
        }
        _ => {
            if let Some(field) = Field::of_tag(tag) {
                reference.add(field, value);
            }
        }
    };
    for line in text.trim_start_matches('\u{feff}').lines() {
        let tag = line.get(..2).filter(|tag| {
            tag.bytes().all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())
                && line[2..].trim_start_matches(' ').starts_with('-')
        });
        if let Some(tag) = tag {
            finish(&last, &value);
            tag.clone_into(&mut last);
            line[2..].trim_start_matches(' ')[1..].trim().clone_into(&mut value);
        } else {
            value.push('\n');
            value.push_str(line);
        }
    }
    finish(&last, &value);
    let first = reference.get(Field::Pages);
    if !end_page.is_empty() && !first.contains('-') && first != end_page {
        let pages = format!("{first}-{end_page}");
        reference.values.insert(Field::Pages, pages.trim_start_matches('-').to_owned());
    }
    reference
}

/// Returns the type of EndNote for a type of an RIS file.
fn ris_kind(kind: &str) -> &'static str {
    match kind {
        "JOUR" => "Journal Article",
        "EJOUR" => "Electronic Article",
        "MGZN" => "Magazine Article",
        "NEWS" => "Newspaper Article",
        "BOOK" => "Book",
        "EBOOK" => "Electronic Book",
        "EDBOOK" => "Edited Book",
        "CHAP" => "Book Section",
        "ECHAP" => "Electronic Book Section",
        "CONF" => "Conference Proceedings",
        "CPAPER" => "Conference Paper",
        "THES" => "Thesis",
        "RPRT" => "Report",
        "ELEC" | "BLOG" => "Web Page",
        "UNPB" => "Unpublished Work",
        "MANSCPT" => "Manuscript",
        "COMP" => "Computer Program",
        "DATA" => "Dataset",
        "PAT" => "Patent",
        "MAP" => "Map",
        "PCOMM" => "Personal Communication",
        _ => "Generic",
    }
}
