use std::rc::Rc;

use super::journal::{self, Overlay};
use super::{Fault, HEADER, Result, START, long, short};
use crate::Files;

/// The size of each read in bytes.
const CHUNK: u32 = 256 * 1024;
/// The maximum number of chunks that stay in the memory.
const MOST_CHUNKS: usize = 64;
/// The number of pages if the header does not have it. This is only a limit for damaged files.
const MOST_PAGES: usize = 1 << 22;

/// A part of the database or of its journal. It has a mark for the journal, a number and the content.
type Chunk = ((bool, u64), Rc<[u8]>);

/// The pages of a database.
pub struct Pager<'a, F> {
    files: &'a F,
    path: String,
    header: Vec<u8>,
    /// The size of a page in bytes.
    size: u32,
    /// The part of a page that has content.
    usable: usize,
    count: usize,
    /// The pages that are in a journal and not in the database.
    overlay: Overlay,
    /// The chunks of the database and of the journal, from the last one that was used.
    chunks: Vec<Chunk>,
    /// The parts that another program changes with each write, from before the first page.
    first: Vec<Vec<u8>>,
}

impl<'a, F: Files> Pager<'a, F> {
    pub async fn open(files: &'a F, path: &str) -> Result<Self> {
        let first = stamp(files, path).await?;
        let header = first.first().cloned().unwrap_or_default();
        if !header.starts_with(START) {
            return Err(Fault::Other);
        }
        if header.len() < HEADER {
            return Err(Fault::Damaged("the header is too short"));
        }
        let size = match short(&header, 16)? {
            1 => 0x1_0000,
            size => u32::try_from(size).unwrap_or(0),
        };
        if !size.is_power_of_two() || size < 512 {
            return Err(Fault::Damaged("the size of a page is wrong"));
        }
        let usable = usize::try_from(size).unwrap_or(0).saturating_sub(header[20].into());
        if usable < 480 {
            return Err(Fault::Damaged("a page is too small"));
        }
        let overlay = journal::read(files, path, size).await;
        // An old program changes only the first of these two counters, and not the number of pages.
        let is_known = header[24..28] == header[92..96];
        let own = Some(long(&header, 28)?).filter(|count| is_known && *count > 0);
        let count = overlay.count.or(own).and_then(|count| usize::try_from(count).ok());
        let mut pager = Self {
            files,
            path: path.to_owned(),
            header,
            size,
            usable,
            count: count.unwrap_or(MOST_PAGES),
            overlay,
            chunks: Vec::new(),
            first,
        };
        // A journal can have a newer header.
        let page = pager.page(1).await?;
        pager.header = page[..HEADER].to_vec();
        Ok(pager)
    }

    /// Returns the header of the database, which is at the start of the first page.
    pub fn header(&self) -> &[u8] {
        &self.header
    }

    pub const fn usable(&self) -> usize {
        self.usable
    }

    pub const fn count(&self) -> usize {
        self.count
    }

    pub const fn has_newest(&self) -> bool {
        self.overlay.has_newest
    }

    pub async fn is_unchanged(&self) -> bool {
        self.overlay.is_unchanged(self.files).await
            && stamp(self.files, &self.path).await.is_ok_and(|now| now == self.first)
    }

    /// Returns a page, which has its full size.
    pub async fn page(&mut self, number: u32) -> Result<Vec<u8>> {
        let index = number.checked_sub(1).ok_or(Fault::Damaged("a page has the number 0"))?;
        let place = self.overlay.pages.get(&number).copied();
        let mut at = place.unwrap_or_else(|| u64::from(index) * u64::from(self.size));
        let length = usize::try_from(self.size).unwrap_or(usize::MAX);
        let mut page = Vec::with_capacity(length);
        // A page of a journal can be in two chunks.
        while page.len() < length {
            let chunk = self.chunk(place.is_some(), at / u64::from(CHUNK)).await?;
            let start = usize::try_from(at % u64::from(CHUNK)).unwrap_or(usize::MAX);
            let part = chunk.get(start..).unwrap_or_default();
            let part = &part[..part.len().min(length - page.len())];
            if part.is_empty() {
                return Err(Fault::Damaged("a page is missing"));
            }
            page.extend_from_slice(part);
            at += part.len() as u64;
        }
        Ok(page)
    }

    async fn chunk(&mut self, is_journal: bool, index: u64) -> Result<Rc<[u8]>> {
        let own = (is_journal, index);
        if let Some(place) = self.chunks.iter().position(|(other, _)| *other == own) {
            self.chunks[..=place].rotate_right(1);
        } else {
            let path = if is_journal { &self.overlay.path } else { &self.path };
            let content = self.files.part(path, index * u64::from(CHUNK), CHUNK).await;
            let content = content.map_err(Fault::Unreadable)?;
            self.chunks.truncate(MOST_CHUNKS - 1);
            self.chunks.insert(0, (own, content.into()));
        }
        Ok(Rc::clone(&self.chunks[0].1))
    }
}

/// Returns the header of a database, and the start of each journal beside it. A write of another
/// program changes one of them.
pub async fn stamp(files: &impl Files, path: &str) -> Result<Vec<Vec<u8>>> {
    let header = files.part(path, 0, u32::try_from(HEADER).unwrap_or(0)).await;
    let mut parts = vec![header.map_err(Fault::Unreadable)?];
    for journal in journal::names(files, path).await {
        // A journal can disappear in the meantime.
        let start = files.part(&journal, 0, journal::HEAD).await.unwrap_or_default();
        parts.extend([journal.into_bytes(), start]);
    }
    Ok(parts)
}
