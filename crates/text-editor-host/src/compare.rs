use std::collections::BTreeMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;
use std::time::Duration;

use text_editor_protocol::{Difference, Event, FileId};
use text_editor_text::{Text, matches};

/// The pause between two comparisons, which limits the CPU load during fast typing in a long file.
const PAUSE: Duration = Duration::from_millis(20);

enum Job {
    Open(FileId, Text),
    Edit(FileId, Text),
    Replace(FileId, Text, u64),
    Staged(FileId, Option<String>),
    Close(FileId),
}

struct File {
    text: Text,
    /// The number of edits since the file was opened.
    edits: u64,
    /// The hash of each line of the staged version.
    staged: Option<Vec<u64>>,
    has_news: bool,
}

/// Compares the open files with their staged versions on a separate thread.
#[derive(Clone, Debug)]
pub struct Comparer {
    jobs: Sender<Job>,
}

impl Comparer {
    pub fn start(tell: impl Fn(Event) + Send + 'static) -> Self {
        let (jobs, waiting) = channel();
        thread::spawn(move || compare(&waiting, &tell));
        Self { jobs }
    }

    pub fn open(&self, file: FileId, text: Text) {
        let _ = self.jobs.send(Job::Open(file, text));
    }

    /// Sends the new text after one more edit.
    pub fn edit(&self, file: FileId, text: Text) {
        let _ = self.jobs.send(Job::Edit(file, text));
    }

    /// Sends the new text after a number of edits.
    pub fn replace(&self, file: FileId, text: Text, edits: u64) {
        let _ = self.jobs.send(Job::Replace(file, text, edits));
    }

    /// Sends the staged version of a file, if there is one.
    pub fn stage(&self, file: FileId, text: Option<String>) {
        let _ = self.jobs.send(Job::Staged(file, text));
    }

    pub fn close(&self, file: FileId) {
        let _ = self.jobs.send(Job::Close(file));
    }
}

fn compare(waiting: &Receiver<Job>, tell: &impl Fn(Event)) {
    let mut files: BTreeMap<FileId, File> = BTreeMap::new();
    while let Ok(first) = waiting.recv() {
        for job in std::iter::once(first).chain(waiting.try_iter()) {
            take(&mut files, job);
        }
        let mut has_compared = false;
        for (file, open) in files.iter_mut().filter(|(_, open)| open.has_news) {
            open.has_news = false;
            let differences = open.staged.as_ref().map_or_default(|staged| {
                has_compared = true;
                differences(staged, &lines(&open.text.to_string()))
            });
            tell(Event::Differences { file: *file, edits: open.edits, differences });
        }
        if has_compared {
            thread::sleep(PAUSE);
        }
    }
}

fn take(files: &mut BTreeMap<FileId, File>, job: Job) {
    match job {
        Job::Open(file, text) => {
            files.insert(file, File { text, edits: 0, staged: None, has_news: false });
        }
        Job::Edit(file, text) => {
            if let Some(file) = files.get_mut(&file) {
                file.text = text;
                file.edits += 1;
                file.has_news |= file.staged.is_some();
            }
        }
        Job::Replace(file, text, edits) => {
            if let Some(file) = files.get_mut(&file) {
                (file.text, file.edits) = (text, edits);
                file.has_news |= file.staged.is_some();
            }
        }
        Job::Staged(file, text) => {
            if let Some(file) = files.get_mut(&file) {
                file.has_news = file.staged.is_some() || text.is_some();
                file.staged = text.as_deref().map(lines);
            }
        }
        Job::Close(file) => {
            files.remove(&file);
        }
    }
}

/// Returns a hash for each line with its line break. A line break at the end does not start another
/// line.
fn lines(text: &str) -> Vec<u64> {
    let number = |line: &str| {
        let mut hasher = DefaultHasher::new();
        line.hash(&mut hasher);
        hasher.finish()
    };
    text.split_inclusive('\n').map(number).collect()
}

fn differences(old: &[u64], new: &[u64]) -> Vec<Difference> {
    let mut found = Vec::new();
    let (mut i, mut j) = (0, 0);
    for (next_i, next_j) in matches(old, new).into_iter().chain([(old.len(), new.len())]) {
        if (i, j) != (next_i, next_j) {
            found.push(Difference { lines: j..next_j, removed: next_i - i });
        }
        (i, j) = (next_i + 1, next_j + 1);
    }
    found
}

#[cfg(test)]
mod tests {
    use std::fmt::Write;
    use std::time::Instant;

    use super::*;

    fn between(old: &str, new: &str) -> Vec<(usize, usize, usize)> {
        let found = differences(&lines(old), &lines(new)).into_iter();
        found.map(|found| (found.lines.start, found.lines.end, found.removed)).collect()
    }

    #[test]
    fn new_changed_and_deleted_lines_are_told_apart() {
        let old = "a\nb\nc\nd\n";
        assert_eq!(between(old, old), []);
        assert_eq!(between(old, "a\nx\ny\nb\nc\nd\n"), [(1, 3, 0)]);
        assert_eq!(between(old, "a\nx\nc\n"), [(1, 2, 1), (3, 3, 1)]);
        assert_eq!(between(old, "c\nd\n"), [(0, 0, 2)]);
        assert_eq!(between(old, "a\nb\nc\nd\ne"), [(4, 5, 0)]);
        assert_eq!(between(old, "a\nb\nc\nd"), [(3, 4, 1)]);
        assert_eq!(between("", "a\n"), [(0, 1, 0)]);
        assert_eq!(between("a\n", ""), [(0, 0, 1)]);
    }

    #[test]
    fn a_long_new_function_between_other_changes_is_new() {
        let function = |name: &str, lines: usize| {
            let lines: Vec<_> = (0..lines).map(|line| format!("    {name}({line});\n")).collect();
            format!("fn {name}() {{\n{}}}\n\n", lines.concat())
        };
        let old: String = (0..19).map(|number| function(&format!("f{number}"), 6)).collect();
        for length in [40, 49, 60, 200] {
            let new = old.replace("f0(0)", "g(0)").replace("f18(5)", "g(5)");
            let new = new.replace("fn f9()", &(function("long", length) + "fn f9()"));
            let found = between(&old, &new);
            let expected = [(1, 2, 1), (81, 81 + length + 3, 0), (171 + length, 172 + length, 1)];
            assert_eq!(found, expected, "{length}");
        }
    }

    #[test]
    fn only_the_last_of_many_edits_counts() {
        let (sender, told) = channel();
        let comparer = Comparer::start(move |event| {
            let _ = sender.send(event);
        });
        let file = FileId(1);
        comparer.open(file, Text::from("a\n"));
        comparer.edit(file, Text::from("x\n"));
        comparer.stage(file, Some("a\n".into()));
        comparer.edit(file, Text::from("a\nb\n"));
        let last = Difference { lines: 1..2, removed: 0 };
        let is_last = |event: &Event| matches!(event, Event::Differences { edits: 2, differences, .. } if *differences == [last.clone()]);
        let long = Duration::from_secs(20);
        while !is_last(&told.recv_timeout(long).unwrap()) {}
        comparer.replace(file, Text::from("a\n"), 7);
        let same = Event::Differences { file, edits: 7, differences: Vec::new() };
        assert_eq!(told.recv_timeout(long).unwrap(), same);
        comparer.replace(file, Text::from("a\nb\n"), 2);
        comparer.stage(file, None);
        let nothing = Event::Differences { file, edits: 2, differences: Vec::new() };
        assert_eq!(told.recv_timeout(long).unwrap(), nothing);
        comparer.edit(file, Text::from(""));
        assert!(told.recv_timeout(Duration::from_millis(100)).is_err());
    }

    #[test]
    fn a_long_file_with_many_changes_is_compared_in_time() {
        let mut texts = [String::new(), String::new()];
        for line in 0..20_000 {
            writeln!(texts[0], "    let value{line} = {};", line % 7).unwrap();
            let name = if line % 40 == 0 { "other" } else { "value" };
            writeln!(texts[1], "    let {name}{line} = {};", line % 7).unwrap();
        }
        let start = Instant::now();
        assert_eq!(between(&texts[0], &texts[1]).len(), 500);
        assert!(start.elapsed() < Duration::from_secs(1), "{:?}", start.elapsed());
    }
}
