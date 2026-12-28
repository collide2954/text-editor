//! An open file with its requests and their responses.

use std::collections::BTreeMap;
use std::rc::Rc;

use text_editor_interface::http::Response;
use text_editor_interface::{
    Block, BlockId, BlockMirror, Button, ButtonIcon, ButtonMirror, DocumentId, FromPlugin, skeleton,
};
use tokio::sync::oneshot;

use crate::compose::outline;
use crate::shown::{Arrived, End};
use crate::source::{Request, Source};
use crate::variables::Scope;

/// The ID of a request, which stays the same while the user edits its text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Key(pub u64);

/// A place in the keyring, with the name of a variable and the server that gets its value.
pub type Vault = (String, String);

/// An open file, and what the editor shows of it.
#[derive(Debug, Default)]
pub struct Page {
    path: String,
    text: String,
    source: Source,
    /// The keys of the requests, and their texts.
    keys: Vec<(Key, String)>,
    last_key: u64,
    entries: BTreeMap<Key, Entry>,
    /// The number of changes since the editor sent the whole text.
    changes: u32,
    blocks: BlockMirror,
    buttons: ButtonMirror,
    runs: bool,
    /// Whether the editor has to get the blocks again.
    pub has_changed: bool,
}

/// The state of a request that the user has sent.
#[derive(Debug, Default)]
struct Entry {
    arrived: Option<Arrived>,
    /// The request at the time of its response.
    outline: String,
    is_old: bool,
    is_folded: bool,
    running: Option<Running>,
    /// The hidden values that the request has used.
    vaults: Vec<Vault>,
}

/// A request that waits for its response. It ends when this is dropped.
#[derive(Debug)]
pub struct Running {
    /// The number of the run.
    pub number: u64,
    pub outline: String,
    /// Ends the work.
    pub stop: oneshot::Sender<()>,
}

/// A request with the state of its file at the time of the command.
#[derive(Clone, Debug)]
pub struct Order {
    pub key: Key,
    pub path: String,
    pub source: Source,
    pub request: Request,
    /// The responses by the names of their requests.
    pub responses: BTreeMap<String, Rc<Response>>,
}

impl Page {
    pub fn new(path: String, text: String) -> Self {
        let mut page = Self::default();
        page.renew(path, text);
        page
    }

    /// Changes the path and the whole text. The responses stay with their requests.
    pub fn renew(&mut self, path: String, text: String) {
        self.path = path;
        self.set_text(text);
        self.changes = 0;
        (self.blocks, self.buttons) = (BlockMirror::default(), ButtonMirror::default());
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    /// Changes the text after an edit of the user.
    pub fn edit(&mut self, text: String) {
        self.set_text(text);
        self.changes += 1;
    }

    fn set_text(&mut self, text: String) {
        self.text = text;
        self.source = Source::read(&self.text);
        let lines: Vec<_> = self.text.split('\n').collect();
        let own = |request: &Request| lines[request.start..=request.last].join("\n");
        let texts = self.source.requests.iter().map(own).collect();
        self.keys = matched(&self.keys, texts, &mut self.last_key);
        self.entries.retain(|key, _| self.keys.iter().any(|(own, _)| own == key));
        let responses = BTreeMap::new();
        for ((key, _), request) in self.keys.iter().zip(&self.source.requests) {
            if let Some(entry) = self.entries.get_mut(key) {
                let scope = Scope::new(&self.source, request, &responses);
                entry.is_old = entry.outline != outline(request, &scope);
            }
        }
        self.has_changed = true;
    }

    /// Returns the request at a position of the text.
    pub fn at(&self, position: u32) -> Option<Key> {
        let position = usize::try_from(position).unwrap_or(usize::MAX);
        let line = self.text.chars().take(position).filter(|letter| *letter == '\n').count();
        self.source.at(line).map(|index| self.keys[index].0)
    }

    fn request(&self, key: Key) -> Option<&Request> {
        let index = self.keys.iter().position(|(own, _)| *own == key)?;
        self.source.requests.get(index)
    }

    pub fn order(&self, key: Key) -> Option<Order> {
        let request = self.request(key)?.clone();
        let mut responses = BTreeMap::new();
        for ((key, _), own) in self.keys.iter().zip(&self.source.requests) {
            let arrived = self.entries.get(key).and_then(|entry| entry.arrived.as_ref());
            if let (Some(name), Some(End::Response(shown))) =
                (&own.name, arrived.map(|arrived| &arrived.end))
            {
                responses.insert(name.clone(), Rc::clone(&shown.response));
            }
        }
        let (path, source) = (self.path.clone(), self.source.clone());
        Some(Order { key, path, source, request, responses })
    }

    /// Records that a request runs. An earlier run of it ends.
    pub fn start(&mut self, key: Key, running: Running, vaults: Vec<Vault>) {
        if self.request(key).is_some() {
            let entry = self.entries.entry(key).or_default();
            (entry.running, entry.vaults, entry.is_folded) = (Some(running), vaults, false);
            self.has_changed = true;
        }
    }

    /// Records the end of a run, and returns whether it was the current one.
    pub fn finish(&mut self, key: Key, number: u64, arrived: Arrived) -> bool {
        let entry = self.entries.get_mut(&key);
        let entry =
            entry.filter(|own| own.running.as_ref().is_some_and(|run| run.number == number));
        let Some(entry) = entry else { return false };
        entry.outline = entry.running.take().map_or_default(|running| running.outline);
        entry.arrived = Some(arrived);
        // The text can have changed since the start.
        let text = std::mem::take(&mut self.text);
        self.set_text(text);
        true
    }

    /// Stops a request, or else all requests of the file. Returns whether one was running.
    pub fn stop(&mut self, key: Option<Key>) -> bool {
        let runs = |key: &Key| self.entries.get(key).is_some_and(|entry| entry.running.is_some());
        let only = key.filter(runs);
        let mut has_run = false;
        for (key, entry) in &mut self.entries {
            if only.is_none_or(|only| only == *key)
                && let Some(running) = &mut entry.running
            {
                // The work ends, and then reports its end.
                let (unused, _) = oneshot::channel();
                let _ = std::mem::replace(&mut running.stop, unused).send(());
                has_run = true;
            }
        }
        has_run
    }

    /// Folds a response or shows it again. Returns whether there is one.
    pub fn fold(&mut self, key: Key) -> bool {
        let entry = self.entries.get_mut(&key).filter(|entry| entry.arrived.is_some());
        let has_response = entry.is_some();
        if let Some(entry) = entry {
            entry.is_folded = !entry.is_folded;
            self.has_changed = true;
        }
        has_response
    }

    /// Returns the end of the last run of a request, and whether the request has changed since then.
    pub fn arrived(&self, key: Key) -> Option<(&Arrived, bool)> {
        let entry = self.entries.get(&key)?;
        Some((entry.arrived.as_ref()?, entry.is_old || entry.running.is_some()))
    }

    /// Returns the ends of all runs.
    pub fn all_arrived(&mut self) -> impl Iterator<Item = &mut Arrived> {
        self.entries.values_mut().filter_map(|entry| entry.arrived.as_mut())
    }

    /// Returns the places of the hidden values that a request has used.
    pub fn vaults(&self, key: Key) -> &[Vault] {
        self.entries.get(&key).map_or(&[], |entry| &entry.vaults)
    }

    /// Returns the block for the response to a request.
    pub const fn block(key: Key) -> BlockId {
        BlockId(key.0)
    }

    /// Returns the messages that show the current state in blocks with this width.
    pub fn show(&mut self, document: DocumentId, width: usize) -> Vec<FromPlugin> {
        self.has_changed = false;
        let starts = starts(&self.text);
        let start = |line: usize| starts.get(line).copied().unwrap_or_default();
        let (mut blocks, mut buttons, mut runs) = (Vec::new(), Vec::new(), false);
        for ((key, _), request) in self.keys.iter().zip(&self.source.requests) {
            let entry = self.entries.get(key);
            let is_running = entry.is_some_and(|entry| entry.running.is_some());
            runs |= is_running;
            buttons.push(button(start(request.start), is_running));
            let Some(entry) = entry else { continue };
            let lines = match &entry.arrived {
                Some(arrived) => arrived.block(width),
                // The state and the first lines of a short response.
                None => skeleton::lines(&[(0, width.min(WAITING))], 4),
            };
            blocks.push(Block {
                id: Self::block(*key),
                position: start(request.last),
                lines: Some(lines),
                is_old: entry.arrived.is_some() && (entry.is_old || is_running),
                is_folded: entry.is_folded,
            });
        }
        let mut messages = Vec::new();
        messages.extend(self.blocks.update(document, self.changes, blocks));
        messages.extend(self.buttons.update(document, self.changes, buttons));
        if self.runs != runs {
            self.runs = runs;
            let state = if runs { "run".into() } else { String::new() };
            messages.push(FromPlugin::DocumentStatus { document, state, note: String::new() });
        }
        messages
    }
}

/// The usual width of a line in a response that has not arrived.
const WAITING: usize = 48;

/// Returns the button after the first line of a request.
fn button(position: u32, is_running: bool) -> Button {
    let (command, label, icon) = if is_running {
        ("http-stop", "Stop", ButtonIcon::Stop)
    } else {
        ("http-send", "Send", ButtonIcon::Start)
    };
    Button { position, command: Some(command.into()), label: label.into(), icon: Some(icon) }
}

/// Returns the position of the start of each line, in characters.
fn starts(text: &str) -> Vec<u32> {
    let mut starts = vec![0];
    let ends = (1..).zip(text.chars()).filter(|(_, letter)| *letter == '\n');
    starts.extend(ends.map(|(next, _)| next));
    starts
}

/// Finds the requests of the old text in the new one, and returns the keys for the new texts. The
/// requests before and after an edit are the same. Among the others, one keeps its key if it has the
/// same text or the same first line, or if the edit has not changed their number.
fn matched(old: &[(Key, String)], new: Vec<String>, last: &mut u64) -> Vec<(Key, String)> {
    let is_same = |(old, new): &(&(Key, String), &String)| old.1 == **new;
    let before = old.iter().zip(&new).take_while(is_same).count();
    let most = old.len().min(new.len()) - before;
    let after = old.iter().rev().zip(new.iter().rev()).take(most).take_while(is_same).count();
    let (old_end, new_end) = (old.len() - after, new.len() - after);
    let mut keys: Vec<Option<Key>> = vec![None; new.len()];
    for index in 0..before {
        keys[index] = Some(old[index].0);
    }
    for index in 0..after {
        keys[new_end + index] = Some(old[old_end + index].0);
    }
    let mut left: Vec<_> = old[before..old_end].iter().map(Some).collect();
    let is_same = |old: &str, new: &str| old == new;
    let has_same_start = |old: &str, new: &str| first_line(old) == first_line(new);
    for test in [is_same as fn(&str, &str) -> bool, has_same_start] {
        for index in before..new_end {
            if keys[index].is_none() {
                let found =
                    left.iter_mut().find(|own| own.is_some_and(|own| test(&own.1, &new[index])));
                keys[index] = found.and_then(Option::take).map(|(key, _)| *key);
            }
        }
    }
    if old_end == new_end {
        for (key, own) in keys[before..new_end].iter_mut().zip(left) {
            *key = key.or(own.map(|(key, _)| *key));
        }
    }
    let mut next = || {
        *last += 1;
        Key(*last)
    };
    keys.into_iter().map(|key| key.unwrap_or_else(&mut next)).zip(new).collect()
}

fn first_line(text: &str) -> &str {
    text.lines().next().unwrap_or_default().trim()
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use proptest::prelude::*;

    use super::*;
    use crate::masks::Masks;
    use crate::shown::Shown;

    fn page(text: &str) -> Page {
        Page::new("/a.http".into(), text.into())
    }

    /// Sends the request at a position, and receives a response at once.
    fn send(page: &mut Page, position: u32) -> Key {
        let key = page.at(position).unwrap();
        let order = page.order(key).unwrap();
        let scope = Scope::new(&order.source, &order.request, &order.responses);
        let outline = outline(&order.request, &scope);
        let (stop, _) = oneshot::channel();
        page.start(key, Running { number: 1, outline, stop }, Vec::new());
        assert!(page.finish(key, 1, arrived()));
        key
    }

    fn arrived() -> Arrived {
        let response = Response { code: 200, body: b"a".into(), ..Response::default() };
        let end = End::Response(Shown::new(response, &Masks::default()));
        let title = String::new();
        Arrived { number: 1, title, time: Duration::ZERO, notes: Vec::new(), end }
    }

    /// Returns the positions of the blocks, and whether they are old.
    fn blocks(page: &mut Page) -> Vec<(u32, bool)> {
        page.blocks = BlockMirror::default();
        page.show(DocumentId(1), 80)
            .into_iter()
            .find_map(|message| match message {
                FromPlugin::Blocks { blocks, .. } => {
                    Some(blocks.iter().map(|block| (block.position, block.is_old)).collect())
                }
                _ => None,
            })
            .unwrap_or_default()
    }

    #[test]
    fn a_response_stays_below_its_request() {
        let mut page = page("GET é\nA: 1\n\n###\nGET b\n\n");
        send(&mut page, 14);
        assert_eq!(blocks(&mut page), [(16, false)]);
        page.edit("GET é\nA: 1\nB: 2\n\n###\nGET b\n\n".into());
        assert_eq!(blocks(&mut page), [(21, false)]);
        page.edit("GET a0\n###\nGET é\nA: 1\n\n###\nGET b\n".into());
        assert_eq!(blocks(&mut page), [(27, false)]);
        page.edit("GET a0\n###\nGET é\nA: 1\n\n###\nGET bc\n".into());
        assert_eq!(blocks(&mut page), [(27, true)]);
        page.edit("GET a0\n###\nGET é\nA: 1\n".into());
        assert_eq!(blocks(&mut page), []);
    }

    #[test]
    fn a_response_is_old_as_long_as_the_request_differs() {
        let mut own = page("@id = 1\nGET {{id}}/{{token}}\nA: 1\n");
        send(&mut own, 9);
        for (text, is_old) in [
            ("@id = 1\nGET {{id}}/{{token}}\n# a comment\nA: 1\n\n", false),
            ("@id = 2\nGET {{id}}/{{token}}\nA: 1\n", true),
            ("@id = 1\nGET 1/{{token}}\nA: 1", false),
            ("@id = 1\nGET {{id}}/{{token}}\nA: 2\n", true),
            ("@id = 1\nPOST {{id}}/{{token}}\nA: 1\n", true),
            ("@id = 1\nGET {{id}}/{{token}}\nA: 1\n\nbody", true),
            ("@id = 1\nGET {{id}}/{{token}}\nA: 1\n", false),
        ] {
            own.edit(text.into());
            assert_eq!(
                blocks(&mut own).iter().map(|own| own.1).collect::<Vec<_>>(),
                [is_old],
                "{text}"
            );
        }
        // The user has changed the request while it was running.
        let key = own.at(9).unwrap();
        let (stop, _) = oneshot::channel();
        own.start(key, Running { number: 2, outline: "another".into(), stop }, Vec::new());
        assert!(!own.finish(key, 1, arrived()));
        assert!(own.finish(key, 2, arrived()));
        assert!(blocks(&mut own)[0].1);
    }

    #[test]
    fn the_whole_text_can_arrive_again() {
        let mut page = page("GET a\n###\nGET b\n");
        send(&mut page, 12);
        page.show(DocumentId(1), 80);
        page.renew("/b.http".into(), "GET a\n\n###\nGET b\n".into());
        let messages = page.show(DocumentId(1), 80);
        let FromPlugin::Blocks { blocks, .. } = &messages[0] else { panic!("{messages:?}") };
        assert!(blocks[0].lines.is_some());
    }

    #[test]
    fn a_stop_ends_one_request_or_all_of_them() {
        let mut page = page("GET a\n###\nGET b\n###\nGET c\n");
        let mut stops = Vec::new();
        let mut start = |page: &mut Page, position| {
            let (stop, stopped) = oneshot::channel();
            let key = page.at(position).unwrap();
            page.start(key, Running { number: 1, outline: String::new(), stop }, Vec::new());
            stops.push(stopped);
        };
        start(&mut page, 0);
        start(&mut page, 12);
        let [one, two] = &mut stops[..] else { panic!("two requests") };
        assert!(page.stop(page.at(0)));
        assert_eq!(one.try_recv(), Ok(()));
        assert_eq!(two.try_recv(), Err(oneshot::error::TryRecvError::Empty));
        assert!(page.stop(page.at(22)));
        assert_eq!(two.try_recv(), Ok(()));
    }

    proptest! {
        #[test]
        fn each_request_has_one_key(old in "[ab]{0,8}", new in "[abc]{0,8}") {
            let texts = |text: &str| text.chars().map(String::from).collect::<Vec<_>>();
            let mut last = 0;
            let old = matched(&[], texts(&old), &mut last);
            let new_texts = texts(&new);
            let keys = matched(&old, new_texts.clone(), &mut last);
            prop_assert_eq!(keys.iter().map(|own| own.1.clone()).collect::<Vec<_>>(), new_texts);
            let mut own: Vec<_> = keys.iter().map(|own| own.0).collect();
            own.sort();
            own.dedup();
            prop_assert_eq!(own.len(), keys.len());
        }
    }
}
