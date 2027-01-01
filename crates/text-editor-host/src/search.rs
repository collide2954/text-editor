//! The search in the files of a project.

use std::collections::HashMap;
use std::io::Read;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::{fs, thread};

use text_editor_protocol::{Answer, FoundFile, FoundPart, LONGEST_FILE, Problem};
use text_editor_text::{Query, Text, positions};

use crate::files::decode;
use crate::project;

/// The largest number of lines in the results.
const MOST_LINES: usize = 5000;
/// The number of lines after which the next line starts a new part. Without a limit, a search that finds
/// each line of a long file would return all of the file or nothing.
const PART: usize = 100;
/// The largest size of the results.
const MOST_BYTES: usize = 4 * 1024 * 1024;
/// The largest size of the text before and after a match in its line. A generated file can have all of
/// its code in one line.
const AROUND: usize = 1000;
/// The size of the start of a file that shows whether it is text.
const START: usize = 8 * 1024;

/// The number of the last search. An earlier one ends as soon as it sees a later number.
#[derive(Clone, Debug, Default)]
pub struct Last(Arc<AtomicU64>);

impl Last {
    /// Starts a search, which stops the one before it.
    pub fn next(&self) -> Turn {
        Turn { own: self.0.fetch_add(1, Ordering::Relaxed) + 1, last: Arc::clone(&self.0) }
    }
}

/// The number of a search.
#[derive(Debug)]
pub struct Turn {
    own: u64,
    last: Arc<AtomicU64>,
}

impl Turn {
    fn is_over(&self) -> bool {
        self.last.load(Ordering::Relaxed) != self.own
    }
}

/// Searches the files of a project. `open` has the texts of the open files with their full paths. With
/// `all`, the search includes the ignored files.
///
/// The results are in the order of the paths, and they end at the same match in each search.
pub fn search(
    root: &Path,
    query: &Query,
    all: bool,
    open: &HashMap<PathBuf, Text>,
    turn: &Turn,
) -> Result<Answer, Problem> {
    let mut paths = project::own_files(root, all, || turn.is_over());
    // A new file is not on the disk yet.
    let new = open.keys().filter(|path| !path.exists());
    paths.extend(new.filter_map(|path| project::inside(root, path)));
    paths.sort_unstable();
    paths.dedup();
    let (next, is_full) = (AtomicUsize::new(0), AtomicBool::new(false));
    let results = Mutex::new(Results::default());
    let work = || {
        while !turn.is_over() && !is_full.load(Ordering::Relaxed) {
            let index = next.fetch_add(1, Ordering::Relaxed);
            let Some(path) = paths.get(index) else { return };
            let full = root.join(path);
            let text = open.get(&full).map(Text::to_string).or_else(|| read(&full));
            let parts = text.map_or_default(|text| parts(query, &text));
            let Ok(mut results) = results.lock() else { return };
            if results.add(index, FoundFile { path: path.clone(), parts }) {
                is_full.store(true, Ordering::Relaxed);
            }
        }
    };
    thread::scope(|scope| {
        for _ in 1..thread::available_parallelism().map_or(1, usize::from) {
            scope.spawn(work);
        }
        work();
    });
    if turn.is_over() {
        return Err(Problem::Stopped);
    }
    let results = results.into_inner().unwrap_or_default();
    let root = root.to_string_lossy().into_owned();
    Ok(Answer::Found { root, files: results.files, is_cut: results.is_cut })
}

/// The results of the files up to the first one that is not searched yet.
#[derive(Debug, Default)]
struct Results {
    files: Vec<FoundFile>,
    /// The results of later files with the numbers of the files.
    later: HashMap<usize, FoundFile>,
    /// The number of the first file that is not in `files`.
    next: usize,
    lines: usize,
    bytes: usize,
    is_cut: bool,
}

impl Results {
    /// Adds the results of a file. Returns whether there is no room for more.
    fn add(&mut self, index: usize, file: FoundFile) -> bool {
        self.later.insert(index, file);
        while !self.is_cut
            && let Some(mut file) = self.later.remove(&self.next)
        {
            self.next += 1;
            let count = file.parts.len();
            file.parts.retain(|part| self.has_room(&part.text));
            self.is_cut = file.parts.len() < count;
            if !file.parts.is_empty() {
                self.files.push(file);
            }
        }
        self.is_cut
    }

    fn has_room(&mut self, text: &str) -> bool {
        self.lines += text.matches('\n').count() + 1;
        self.bytes += text.len();
        self.lines <= MOST_LINES && self.bytes <= MOST_BYTES
    }
}

/// Returns the content of a file, or `None` if it is not text that the editor can open.
fn read(path: &Path) -> Option<String> {
    let mut file = fs::File::open(path).ok()?;
    let mut bytes = Vec::new();
    file.by_ref().take(START as u64).read_to_end(&mut bytes).ok()?;
    if bytes.contains(&0) {
        return None;
    }
    file.take(u64::from(LONGEST_FILE)).read_to_end(&mut bytes).ok()?;
    if bytes.len() > LONGEST_FILE as usize {
        return None;
    }
    decode(bytes).ok().map(|(text, _)| text)
}

/// Returns the lines with matches. Lines next to each other are one part.
fn parts(query: &Query, text: &str) -> Vec<FoundPart> {
    let mut found: Vec<(Range<usize>, Vec<Range<usize>>)> = Vec::new();
    let mut lines = 0;
    for own in query.find_bytes(text) {
        let around = around(text, &own);
        match found.last_mut() {
            // Only a line break or nothing is between the two parts.
            Some((last, matches))
                if around.start <= last.end
                    || around.start == last.end + 1 && matches.len() < PART =>
            {
                last.end = last.end.max(around.end);
                matches.push(own);
            }
            // The first part above the limit tells that the results are cut.
            _ if lines > MOST_LINES => break,
            _ => {
                lines += 1;
                found.push((around, vec![own]));
            }
        }
    }
    let (mut line, mut before) = (0, 0);
    let mut position_of = positions(text);
    let parts = found.into_iter().map(|(range, matches)| {
        line += text[before..range.start].matches('\n').count();
        before = range.start;
        let start = position_of(range.start);
        let own = &text[range.clone()];
        let mut position_in = positions(own);
        let matches = matches.into_iter().map(|found| {
            position_in(found.start - range.start)..position_in(found.end - range.start)
        });
        let is_piece = [
            !text[..range.start].is_empty() && !text[..range.start].ends_with('\n'),
            !text[range.end..].is_empty() && !text[range.end..].starts_with('\n'),
        ];
        FoundPart { line, start, text: own.to_owned(), matches: matches.collect(), is_piece }
    });
    parts.collect()
}

/// Returns the lines of a match without the last line break.
fn around(text: &str, found: &Range<usize>) -> Range<usize> {
    let start = text[..found.start].rfind('\n').map_or(0, |line_break| line_break + 1);
    let end = text[found.end..].find('\n').map_or(text.len(), |length| found.end + length);
    let first = text.floor_char_boundary(found.start.saturating_sub(AROUND));
    let last = text.ceil_char_boundary((found.end + AROUND).min(text.len()));
    start.max(first)..end.min(last)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_part_shows_whether_its_line_continues() {
        let query = Query::new("foo", false).unwrap_or_else(|text| panic!("{text}"));
        let long = "x".repeat(3 * AROUND);
        let text = format!("foo\n{long}foo{long}foo\nfoo{long}\n\nfoo");
        let ends: Vec<_> = parts(&query, &text).into_iter().map(|part| part.is_piece).collect();
        let expected = [[false, false], [true, true], [true, true], [false, false]];
        assert_eq!(ends, expected);
    }

    #[test]
    fn the_next_search_stops_the_one_before_it() {
        let last = Last::default();
        let (first, second) = (last.next(), last.next());
        let folder = Path::new("no folder");
        let query = Query::new("a", false).unwrap_or_else(|text| panic!("{text}"));
        let open = HashMap::new();
        let search = |turn| search(folder, &query, false, &open, turn);
        assert_eq!(search(&first), Err(Problem::Stopped));
        assert!(matches!(search(&second), Ok(Answer::Found { .. })));
    }
}
