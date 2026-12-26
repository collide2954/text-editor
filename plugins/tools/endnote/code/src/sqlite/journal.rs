//! The files beside a database. A write-ahead log has pages that are newer than those of the database. A
//! rollback journal has the old content of the pages that a program is changing.

use std::collections::HashMap;

use text_editor_interface::path;

use super::{Fault, Result, long};
use crate::Files;

/// The size of the start of a journal that changes with each write, in bytes.
pub const HEAD: u32 = 32;
/// The size of the start of each page in a log in bytes.
const FRAME: usize = 24;
/// The size of the numbers at the start of a rollback journal in bytes.
const ROLLBACK: usize = 28;
/// The first bytes of a rollback journal.
const MAGIC: [u8; 8] = [0xd9, 0xd5, 0x05, 0xf9, 0x20, 0xa1, 0x63, 0xd7];
/// The size of each read in bytes.
const CHUNK: usize = 1024 * 1024;

/// The pages of a journal that take the place of those in the database.
#[derive(Debug)]
pub struct Overlay {
    /// The path of the journal.
    pub path: String,
    /// The position of each page in the journal.
    pub pages: HashMap<u32, u64>,
    /// The number of pages of the database, if the journal has it.
    pub count: Option<u32>,
    /// Whether the newest changes are in the database or in these pages.
    pub has_newest: bool,
    /// The position after the last page of a log, and the bytes that are there.
    end: Option<(u64, Vec<u8>)>,
}

impl Overlay {
    fn empty(path: String) -> Self {
        Self { path, pages: HashMap::new(), count: None, has_newest: true, end: None }
    }

    /// Whether the log still ends at the same place.
    pub async fn is_unchanged(&self, files: &impl Files) -> bool {
        let Some((end, bytes)) = &self.end else { return true };
        let now = files.part(&self.path, *end, u32::try_from(FRAME).unwrap_or(0)).await;
        now.is_ok_and(|now| now == *bytes)
    }
}

/// Returns the paths of the journals that are beside a database. The SQLite of EndNote can shorten the
/// extensions to three letters, such as `sdb.nal` for the journal of `sdb.eni`.
pub async fn names(files: &impl Files, file: &str) -> Vec<String> {
    let (folder, name) = (path::parent(file).unwrap_or_default(), path::name(file));
    let stem = name.rfind('.').map_or(name, |end| &name[..end]);
    let known = [
        format!("{name}-wal"),
        format!("{stem}.wal"),
        format!("{name}-journal"),
        format!("{stem}.nal"),
    ];
    let there = files.names(folder).await.unwrap_or_default();
    let known = known.iter().filter(|own| there.contains(own));
    known.map(|own| path::join(folder, own)).collect()
}

/// Reads the journals of a database with pages of this size. If a journal cannot be read, the newest
/// changes are missing.
pub async fn read(files: &impl Files, file: &str, size: u32) -> Overlay {
    let mut has_newest = true;
    for path in names(files, file).await {
        let mut overlay = Overlay::empty(path.clone());
        let mut stream = Stream { files, path: &path, start: 0, buffer: Vec::new() };
        let result = if path.ends_with("wal") {
            read_log(&mut stream, size, &mut overlay).await
        } else {
            read_rollback(&mut stream, size, &mut overlay).await
        };
        has_newest &= overlay.has_newest && result.is_ok();
        if !overlay.pages.is_empty() || overlay.end.is_some() {
            return Overlay { has_newest, ..overlay };
        }
    }
    Overlay { has_newest, ..Overlay::empty(String::new()) }
}

/// A file that is read from the start to the end.
struct Stream<'a, F> {
    files: &'a F,
    path: &'a str,
    /// The position of the buffer in the file.
    start: u64,
    buffer: Vec<u8>,
}

impl<F: Files> Stream<'_, F> {
    /// Returns the bytes at a position, or fewer at the end of the file. The positions only grow.
    async fn at(&mut self, at: u64, length: usize) -> Result<&[u8]> {
        let skipped = usize::try_from(at.saturating_sub(self.start)).unwrap_or(usize::MAX);
        let mut end = skipped.saturating_add(length);
        let mut from = skipped;
        if self.buffer.len() < end {
            self.buffer.drain(..skipped.min(self.buffer.len()));
            (self.start, from, end) = (at, 0, length);
        }
        while self.buffer.len() < end {
            let next = self.start + self.buffer.len() as u64;
            let count = u32::try_from(CHUNK).unwrap_or(u32::MAX);
            let content = self.files.part(self.path, next, count).await;
            let content = content.map_err(Fault::Unreadable)?;
            if content.is_empty() {
                break;
            }
            self.buffer.extend(content);
        }
        Ok(&self.buffer[from..end.min(self.buffer.len())])
    }
}

/// Adds the pages of all complete changes in a write-ahead log.
async fn read_log(
    stream: &mut Stream<'_, impl Files>,
    size: u32,
    overlay: &mut Overlay,
) -> Result<()> {
    let header = stream.at(0, 32).await?.to_vec();
    if header.len() < 32 {
        return Ok(());
    }
    let read: fn([u8; 4]) -> u32 = match long(&header, 0)? {
        0x377f_0682 => u32::from_le_bytes,
        0x377f_0683 => u32::from_be_bytes,
        _ => return Ok(()),
    };
    let mut sum = add([0; 2], &header[..24], read);
    if long(&header, 8)? != size || sum != [long(&header, 24)?, long(&header, 28)?] {
        return Ok(());
    }
    let length = FRAME + usize::try_from(size).unwrap_or(0);
    // The pages of a change that is not complete yet.
    let mut new = Vec::new();
    let mut at = 32;
    loop {
        let frame = stream.at(at, length).await?;
        let is_own = frame.len() == length && frame[8..16] == header[16..24];
        let next = is_own.then(|| add(add(sum, &frame[..8], read), &frame[FRAME..], read));
        let stored = [long(frame, 16).ok(), long(frame, 20).ok()];
        let Some(next) = next.filter(|next| next.map(Some) == stored) else {
            overlay.end = Some((at, frame[..frame.len().min(FRAME)].to_vec()));
            break;
        };
        sum = next;
        new.push((long(frame, 0)?, at + FRAME as u64));
        // The last page of a change has the new number of pages.
        let count = long(frame, 4)?;
        if count > 0 {
            overlay.count = Some(count);
            overlay.pages.extend(new.drain(..));
        }
        at += length as u64;
    }
    overlay.has_newest = new.is_empty();
    Ok(())
}

/// Returns the checksum of a log after more bytes.
fn add([mut one, mut two]: [u32; 2], bytes: &[u8], read: fn([u8; 4]) -> u32) -> [u32; 2] {
    for [a, b, c, d, e, f, g, h] in bytes.as_chunks().0 {
        one = one.wrapping_add(read([*a, *b, *c, *d])).wrapping_add(two);
        two = two.wrapping_add(read([*e, *f, *g, *h])).wrapping_add(one);
    }
    [one, two]
}

/// Adds the old content of the pages that a program is changing. A journal without its first bytes is
/// from a change that has not reached the database yet.
async fn read_rollback(
    stream: &mut Stream<'_, impl Files>,
    size: u32,
    overlay: &mut Overlay,
) -> Result<()> {
    let page = usize::try_from(size).unwrap_or(0);
    let mut at = 0;
    loop {
        let header = stream.at(at, ROLLBACK).await?.to_vec();
        // SQLite can keep a journal after a change, and then writes zeros over its start.
        overlay.has_newest &= at == 0 && header.iter().all(|byte| *byte == 0);
        if header.len() < ROLLBACK || header[..8] != MAGIC {
            return Ok(());
        }
        let numbers = [8, 12, 16, 20, 24].map(|at| long(&header, at).unwrap_or_default());
        let [count, first, pages, sector, own] = numbers;
        if own != size || !sector.is_power_of_two() || !(32..=0x1_0000).contains(&sector) {
            return Ok(());
        }
        overlay.count.get_or_insert(pages);
        at += u64::from(sector);
        // The largest number stands for all records up to the end of the file.
        for _ in 0..count {
            let record = stream.at(at, page + 8).await?;
            if record.len() < page + 8 {
                return Ok(());
            }
            let content = &record[4..page + 4];
            let places = (1..).map_while(|step| page.checked_sub(200 * step));
            let sum = places
                .filter(|place| *place > 0)
                .fold(first, |sum, place| sum.wrapping_add(content[place].into()));
            if sum != long(record, page + 4)? {
                return Ok(());
            }
            overlay.pages.entry(long(record, 0)?).or_insert(at + 4);
            at += page as u64 + 8;
        }
        if count == 0 {
            return Ok(());
        }
        at = at.next_multiple_of(sector.into());
    }
}
