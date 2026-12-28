//! The buffers with the torrents in the editor.

mod commands;
mod details;
mod list;
mod table;

use std::collections::{BTreeMap, BTreeSet};
use std::pin::Pin;
use std::rc::Rc;
use std::time::Duration;

use bytes::Bytes;
use futures_util::StreamExt as _;
use futures_util::stream::FuturesUnordered;
use text_editor_interface::text::cut;
use text_editor_interface::{
    Calls, FromPlugin, Line, Mirror, Opened, QuestionId, SelectedFile, ToPlugin, View, ViewId, cell,
};
use tokio::sync::mpsc::UnboundedSender;

use crate::client::Client;
use crate::editor::{Values, read_file};
use crate::engine::Engine;
use crate::hash::InfoHash;
use crate::saved::Choices;
use crate::shared::Report;
use crate::surroundings::Keep as _;
use crate::torrent::Torrent;
use commands::Question;

/// The view with the list. The numbers after it are for the torrents.
const LIST: ViewId = ViewId(1);
/// The maximum width of the name of a torrent in a question or a message.
const LONGEST_NAME: usize = 60;

/// The end of a task.
#[derive(Debug)]
pub enum Done {
    /// The content of a torrent file.
    Read(Result<Vec<u8>, String>),
    Saved(Result<(), String>),
}

type Task = Pin<Box<dyn Future<Output = Done>>>;

/// The view of one torrent.
#[derive(Debug)]
struct Room {
    hash: InfoHash,
    view: ViewId,
    name: String,
    mirror: Mirror,
    /// Whether the cursor has been at the first file.
    has_cursor: bool,
}

/// The torrents of the user in the editor.
#[derive(Debug)]
pub struct Views<'a> {
    engine: &'a Engine,
    calls: Rc<Calls>,
    editor: UnboundedSender<FromPlugin>,
    /// The files that are being read or written.
    tasks: FuturesUnordered<Task>,
    /// The choices of the user as they are on the disk.
    choices: Choices,
    /// Whether a window uses the plugin.
    is_attached: bool,
    /// Whether the user has ended the client.
    has_ended: bool,
    width: usize,
    /// The list, if it is open.
    list: Option<Mirror>,
    /// The torrent in the list that gets the cursor.
    goal: Option<InfoHash>,
    rooms: Vec<Room>,
    next_view: u32,
    /// The view that the window shows.
    shown: Option<ViewId>,
    questions: BTreeMap<u32, Question>,
    next_question: u32,
    /// The news for the next window.
    news: Vec<String>,
    /// The torrents with a magnet link that were described without a window.
    described: BTreeSet<InfoHash>,
    /// The number in the mode line.
    count: u32,
    /// The messages that follow the next changes of the views.
    later: Vec<FromPlugin>,
}

impl<'a> Views<'a> {
    pub fn new(
        engine: &'a Engine,
        calls: Rc<Calls>,
        editor: UnboundedSender<FromPlugin>,
        choices: Choices,
    ) -> Self {
        Self {
            engine,
            calls,
            editor,
            tasks: FuturesUnordered::new(),
            choices,
            is_attached: false,
            has_ended: false,
            width: 80,
            list: None,
            goal: None,
            rooms: Vec::new(),
            next_view: LIST.0 + 1,
            shown: None,
            questions: BTreeMap::new(),
            next_question: 1,
            news: Vec::new(),
            described: BTreeSet::new(),
            count: 0,
            later: Vec::new(),
        }
    }

    /// Whether the client has to end. Without a window, it continues while a torrent is running.
    pub fn is_over(&self) -> bool {
        let is_idle = || self.tasks.is_empty() && self.running() == 0;
        self.has_ended || (!self.is_attached && is_idle())
    }

    /// Whether the window shows numbers that change with the time.
    pub fn is_live(&self) -> bool {
        self.is_attached && self.shown.is_some() && self.running() > 0
    }

    /// Handles a message of the editor.
    pub fn hear(&mut self, message: ToPlugin) {
        match message {
            ToPlugin::Attached { width, .. } => {
                // Another window can take the place of the first one.
                self.leave_window();
                (self.is_attached, self.width) = (true, width.into());
                let news = std::mem::take(&mut self.news);
                if !news.is_empty() {
                    self.say(news.join(", "));
                }
            }
            ToPlugin::Detached => self.leave_window(),
            ToPlugin::Run { command, place } => self.run(&command, place.as_ref()),
            ToPlugin::Answered { question, answer } => {
                if let (Some(question), Some(answer)) = (self.questions.remove(&question.0), answer)
                {
                    self.use_answer(question, answer);
                }
            }
            ToPlugin::Shown { view, first, end, .. } => {
                if first < end {
                    self.shown = Some(view);
                } else {
                    self.shown.take_if(|shown| *shown == view);
                }
            }
            ToPlugin::Resized { width } => self.width = width.into(),
            ToPlugin::Closed { view } => {
                self.shown.take_if(|shown| *shown == view);
                self.rooms.retain(|room| room.view != view);
                self.list.take_if(|_| view == LIST);
            }
            _ => {}
        }
        self.refresh();
    }

    /// Handles news of the client.
    pub fn receive(&mut self, report: Report) {
        let hash = match &report {
            Report::Described(hash)
            | Report::Complete(hash)
            | Report::Shared(hash)
            | Report::Failed(hash, _) => *hash,
        };
        let name = self.engine.look(|client| client.torrent(hash).map(short_name));
        let name = name.unwrap_or_else(|| "The torrent".into());
        match report {
            Report::Described(_) if self.is_attached => self.offer(hash),
            Report::Described(_) => {
                self.described.insert(hash);
                self.news.push(format!("{name} waits for its start"));
            }
            Report::Complete(_) => self.announce(format!("{name} is complete")),
            Report::Shared(_) => self.announce(format!("{name} has reached its ratio")),
            Report::Failed(_, message) => self.announce(format!("{name}: {message}")),
        }
        self.refresh();
    }

    /// Waits for the end of a task. Without a task, this waits forever.
    pub async fn task(&mut self) -> Done {
        match self.tasks.next().await {
            Some(done) => done,
            None => std::future::pending().await,
        }
    }

    pub fn end_task(&mut self, done: Done) {
        match done {
            Done::Read(Ok(file)) => self.add_file(&file),
            Done::Saved(Ok(())) => {}
            Done::Read(Err(message)) | Done::Saved(Err(message)) => self.say(message),
        }
        self.refresh();
    }

    fn read(&self, file: Opened) {
        let (calls, file) =
            (Rc::clone(&self.calls), SelectedFile::new(Rc::clone(&self.calls), file));
        self.tasks.push(Box::pin(async move { Done::Read(read_file(&calls, &file).await) }));
    }

    /// Changes the choices of the user, and saves them.
    fn choose(&mut self, change: impl FnOnce(&mut Choices)) {
        change(&mut self.choices);
        let (values, value) = (Values(Rc::clone(&self.calls)), Bytes::from(self.choices.write()));
        self.tasks
            .push(Box::pin(async move { Done::Saved(values.save(Choices::NAME, value).await) }));
    }

    fn running(&self) -> usize {
        self.engine.look(|client| client.torrents().filter(|torrent| torrent.is_running()).count())
    }

    fn say(&self, text: impl Into<String>) {
        let _ = self.editor.send(FromPlugin::Say(text.into()));
    }

    /// Shows a message now, or in the next window.
    fn announce(&mut self, text: String) {
        if self.is_attached {
            self.say(text);
        } else {
            self.news.push(text);
        }
    }

    fn ask(&mut self, question: Question, label: String, form: text_editor_interface::Form) {
        let number = self.next_question;
        self.next_question += 1;
        self.questions.insert(number, question);
        let question = QuestionId(number);
        let _ = self.editor.send(FromPlugin::Ask { question, label, form });
    }

    /// Closes everything that only a window needs.
    fn leave_window(&mut self) {
        (self.is_attached, self.count) = (false, 0);
        (self.list, self.shown) = (None, None);
        self.rooms.clear();
        self.questions.clear();
        self.later.clear();
    }

    /// Sends the changes to the editor.
    pub fn refresh(&mut self) {
        if !self.is_attached {
            return;
        }
        let (engine, width) = (self.engine, self.width);
        let running = self.running();
        let update = |mirror: &mut Mirror, id: ViewId, name: String, lines: Vec<Line>| {
            let kind = if id == LIST { "bittorrent" } else { "bittorrent-torrent" };
            let view = View {
                id,
                name,
                kind: kind.into(),
                status: String::new(),
                is_unfinished: false,
                lines,
                input: None,
            };
            for message in mirror.update(view) {
                let _ = self.editor.send(message);
            }
        };
        let now = engine.now();
        if let Some(mirror) = &mut self.list {
            let lines = engine.look(|client| list::lines(client, now, width));
            if let Some(hash) = self.goal.take() {
                self.later.extend(point(LIST, &lines, item(hash)));
            }
            update(mirror, LIST, "*bittorrent*".into(), lines);
        }
        for room in &mut self.rooms {
            let lines = engine.look(|client| {
                client.torrent(room.hash).map(|torrent| details::lines(torrent, now, width))
            });
            match lines {
                Some(lines) => {
                    if !room.has_cursor
                        && let Some(message) = point(room.view, &lines, 0)
                    {
                        room.has_cursor = true;
                        self.later.push(message);
                    }
                    update(&mut room.mirror, room.view, room.name.clone(), lines);
                }
                None => _ = self.editor.send(FromPlugin::Close { view: room.view }),
            }
        }
        self.rooms.retain(|room| engine.look(|client| client.torrent(room.hash).is_some()));
        for message in self.later.drain(..) {
            let _ = self.editor.send(message);
        }
        let count = u32::try_from(running).unwrap_or(u32::MAX);
        if std::mem::replace(&mut self.count, count) != count {
            let _ = self.editor.send(FromPlugin::Count(count));
        }
    }

    /// Lets the client do something for the torrent.
    fn act(&self, act: impl FnOnce(&mut Client, Duration)) {
        self.engine.act(act);
    }
}

/// Returns the name of a torrent for a question or a message.
fn short_name(torrent: &Torrent) -> String {
    cut(torrent.name(), LONGEST_NAME)
}

/// Returns the message that moves the cursor to the first line of an item.
fn point(view: ViewId, lines: &[Line], item: u64) -> Option<FromPlugin> {
    let line = lines.iter().position(|line| line.item == Some(item))?;
    let line = u32::try_from(line).ok()?;
    Some(FromPlugin::Point { view, line, cell: cell(table::INDENT) })
}

/// Returns a number for the lines of a torrent.
fn item(hash: InfoHash) -> u64 {
    hash.0.first_chunk().map_or(0, |bytes| u64::from_be_bytes(*bytes))
}

#[cfg(test)]
mod tests {
    use std::fmt::Write as _;

    use text_editor_interface::skeleton;
    use text_editor_interface::text::{length, moves_text};

    use super::*;
    use crate::address::Filter;
    use crate::client::Addition;
    use crate::magnet::Magnet;
    use crate::metainfo::Metainfo;
    use crate::shared::Settings;
    use crate::torrent::Options;

    /// Returns a torrent file with names from a bad person.
    fn hostile() -> Vec<u8> {
        let mut files = String::new();
        for name in
            ["a\u{202e}gpj.exe", "line\nbreak", "\u{1b}[31mred", &"wide \u{65e5}".repeat(40)]
        {
            write!(files, "d6:lengthi99e4:pathl{}:{name}ee", name.len()).unwrap();
        }
        let name = "good\u{202e}\n name \u{65e5}\u{672c}".repeat(4);
        let info = format!(
            "d5:filesl{files}e4:name{}:{name}12:piece lengthi16384e6:pieces20:{}e",
            name.len(),
            "x".repeat(20)
        );
        format!("d8:announce27:http://user:secret@a.b/key/4:info{info}e").into_bytes()
    }

    #[test]
    fn all_lines_fit_into_the_window_and_show_only_plain_text() {
        let filter = Filter::default();
        let mut client = Client::new(Settings::default(), filter, 1, fastrand::Rng::with_seed(1));
        let options = Options { is_paused: true, ..Options::default() };
        let file = Addition::File(Box::new(Metainfo::read(&hostile()).unwrap()));
        let hash = client.add(file, options, Duration::ZERO).unwrap();
        for width in 1..130 {
            let torrent = client.torrent(hash).unwrap();
            let list = list::lines(&client, Duration::ZERO, width);
            let details = details::lines(torrent, Duration::ZERO, width);
            for line in list.iter().chain(&details) {
                let mut end = 0;
                for piece in &line.pieces {
                    assert!(usize::from(piece.cell) >= end, "{width}: {line:?}");
                    end = usize::from(piece.cell) + length(&piece.text);
                    assert!(!piece.text.chars().any(moves_text), "{line:?}");
                    assert!(!piece.text.contains("secret"), "{line:?}");
                }
                assert!(end <= width || width < 70, "{width}: {line:?}");
            }
        }
        assert_eq!(
            list::lines(&client, Duration::ZERO, 80)
                .iter()
                .filter(|line| line.item.is_some())
                .count(),
            1
        );
    }

    #[test]
    fn nothing_moves_when_the_names_of_the_files_arrive() {
        let start = |addition: Addition, is_paused| {
            let random = fastrand::Rng::with_seed(1);
            let mut client = Client::new(Settings::default(), Filter::default(), 1, random);
            let options = Options { is_paused, ..Options::default() };
            let hash = client.add(addition, options, Duration::ZERO).unwrap();
            (client, hash)
        };
        let texts = |lines: &[Line]| {
            let text = |line: &Line| {
                line.pieces.iter().map(|piece| (piece.cell, piece.text.clone())).collect::<Vec<_>>()
            };
            lines.iter().map(text).collect::<Vec<_>>()
        };
        let place = |lines: &[Line], text: &str| {
            let has = |line: &Line| line.pieces.iter().any(|piece| piece.text == text);
            lines.iter().position(has).unwrap()
        };
        let link = format!("magnet:?xt=urn:btih:{}&dn=short", "a".repeat(40));
        let magnet = || Addition::Magnet(Magnet::read(&link).unwrap());
        let file = Addition::File(Box::new(Metainfo::read(&hostile()).unwrap()));
        let ((waiting, one), (known, other)) = (start(magnet(), false), start(file, true));
        let lines = |client: &Client, hash| {
            details::lines(client.torrent(hash).unwrap(), Duration::ZERO, 90)
        };
        let (before, after) = (lines(&waiting, one), lines(&known, other));
        let bars = before.iter().filter(|line| skeleton::is_pending(line)).count();
        assert_eq!(bars, 1 + skeleton::ROWS);
        for text in ["Size", "Download", "Upload", "Hash"] {
            assert_eq!(place(&before, text), place(&after, text), "{text}");
        }
        // A torrent that waits for the user loads nothing.
        let (paused, hash) = start(magnet(), true);
        assert!(!lines(&paused, hash).iter().any(skeleton::is_pending));
        // The columns of the list do not depend on the names.
        let head = |client| {
            let lines = list::lines(client, Duration::ZERO, 120);
            texts(&lines)[place(&lines, "Name")].clone()
        };
        assert_eq!(head(&waiting), head(&known));
    }
}
