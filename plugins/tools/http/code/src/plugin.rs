//! The connection between the editor and the requests of the open files.

use std::collections::BTreeMap;
use std::future::pending;
use std::pin::Pin;
use std::rc::Rc;

use futures_util::StreamExt as _;
use futures_util::stream::FuturesUnordered;
use text_editor_interface::http::{Limits, send};
use text_editor_interface::{
    Calls, Document, DocumentEvent, DocumentId, DocumentPlace, FromPlugin, Mirror, Place,
    Questions, ToPlugin, View, ViewId, edited,
};
use tokio::select;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};
use tokio::sync::oneshot;
use tokio::time::Instant;

use crate::page::{Key, Page, Running};
use crate::prepare::{REFUSED, Ready, Values};
use crate::shown::{Arrived, End, Shown};

/// The pane with the whole response.
const RESPONSE: ViewId = ViewId(1);
/// Maximum size of the body of a response in bytes.
const LARGEST_BODY: usize = 8 * 1024 * 1024;
/// Maximum number of bytes of the responses of all open files.
const MOST: usize = 64 * 1024 * 1024;

const NO_REQUEST: &str = "The cursor is not in a request";
const NO_RESPONSE: &str = "No response to this request yet";

/// Runs the plugin until the editor closes the connection. A new command replaces the one that still
/// waits for an answer of the user, but not a request that waits for its server.
pub async fn run(mut messages: UnboundedReceiver<ToPlugin>, editor: UnboundedSender<FromPlugin>) {
    let desk = Rc::new(Desk {
        calls: Calls::new(editor.clone()),
        questions: Questions::new(editor.clone()),
        values: Values::default(),
    });
    let mut work: Option<Work> = None;
    let mut running = FuturesUnordered::<Pin<Box<dyn Future<Output = Finished>>>>::new();
    let mut client = Client {
        desk: Rc::clone(&desk),
        editor,
        pages: BTreeMap::new(),
        pane: None,
        widths: [80; 2],
        last: 0,
    };
    loop {
        let news = select! {
            message = messages.recv() => {
                let Some(message) = message else { return };
                let message = desk.calls.receive(message);
                let Some(message) = message.and_then(|own| desk.questions.receive(own)) else {
                    continue;
                };
                client.receive(message)
            }
            done = async {
                match &mut work {
                    Some(work) => work.await,
                    None => pending().await,
                }
            } => {
                work = None;
                client.end(done)
            }
            finished = async {
                match running.next().await {
                    Some(finished) => finished,
                    None => pending().await,
                }
            } => {
                client.finish(finished);
                News::Nothing
            }
        };
        match news {
            News::Nothing => {}
            News::Work(new) => work = Some(new),
            News::NoWork => work = None,
            News::Request(new) => running.push(new),
        }
        client.show();
    }
}

/// The work of a command before its request, which can wait for the user.
type Work = Pin<Box<dyn Future<Output = Done>>>;

/// The result of the work.
enum Done {
    Ready(DocumentId, Box<Ready>),
    Canceled,
    Said(String),
}

/// The end of a request.
struct Finished {
    document: DocumentId,
    key: Key,
    number: u64,
    arrived: Arrived,
}

/// The next step after a message.
enum News {
    Nothing,
    Work(Work),
    /// The work that waits for the user ends.
    NoWork,
    Request(Pin<Box<dyn Future<Output = Finished>>>),
}

struct Desk {
    calls: Calls,
    questions: Questions,
    values: Values,
}

struct Client {
    desk: Rc<Desk>,
    editor: UnboundedSender<FromPlugin>,
    pages: BTreeMap<DocumentId, Page>,
    pane: Option<Pane>,
    /// The widths of a block and of the pane in cells.
    widths: [usize; 2],
    /// The number of the last request that was sent.
    last: u64,
}

/// The view with a whole response.
struct Pane {
    document: DocumentId,
    key: Key,
    mirror: Mirror,
    has_changed: bool,
    /// Whether the user has just opened it.
    is_new: bool,
    /// Whether the view goes to its first line.
    is_turned: bool,
}

impl Client {
    fn tell(&self, message: FromPlugin) {
        let _ = self.editor.send(message);
    }

    fn receive(&mut self, message: ToPlugin) -> News {
        match message {
            // The window is a new one, and it opens its files next.
            ToPlugin::Attached { width, .. } => {
                self.pages.clear();
                self.pane = None;
                self.desk.values.clear();
                self.widths[1] = width.into();
                return News::NoWork;
            }
            ToPlugin::Resized { width } => {
                self.widths[1] = width.into();
                if let Some(pane) = &mut self.pane {
                    pane.has_changed = true;
                }
            }
            ToPlugin::Document(event) => self.follow(event),
            ToPlugin::RunAt { command, place: DocumentPlace { document, position }, .. } => {
                let key = self.pages.get(&document).and_then(|page| page.at(position));
                return self.execute(&command, document, key);
            }
            ToPlugin::Run { command, place: Some(Place { view: RESPONSE, .. }) } => {
                if let Some(Pane { document, key, .. }) = self.pane {
                    return self.execute(&command, document, Some(key));
                }
            }
            ToPlugin::Closed { view: RESPONSE } => self.pane = None,
            _ => {}
        }
        News::Nothing
    }

    fn follow(&mut self, event: DocumentEvent) {
        match event {
            DocumentEvent::Opened(Document { id, path, text, .. }) => match self.pages.get_mut(&id)
            {
                Some(page) => page.renew(path, text),
                None => drop(self.pages.insert(id, Page::new(path, text))),
            },
            DocumentEvent::Changed { document, edits } => {
                if let Some(page) = self.pages.get_mut(&document) {
                    page.edit(edited(page.text(), &edits));
                }
            }
            DocumentEvent::Closed { document } => drop(self.pages.remove(&document)),
            DocumentEvent::Shown { document: Some(_), width } => {
                if self.widths[0] != usize::from(width) {
                    self.widths[0] = width.into();
                    self.pages.values_mut().for_each(|page| page.has_changed = true);
                }
            }
            DocumentEvent::Shown { .. } | DocumentEvent::Saved { .. } => {}
        }
    }

    /// Runs a command, or explains why it cannot run.
    fn execute(&mut self, command: &str, document: DocumentId, key: Option<Key>) -> News {
        self.try_execute(command, document, key).unwrap_or_else(|reason| {
            self.tell(FromPlugin::Say(reason.into()));
            News::Nothing
        })
    }

    fn try_execute(
        &mut self,
        command: &str,
        document: DocumentId,
        key: Option<Key>,
    ) -> Result<News, &'static str> {
        let Some(page) = self.pages.get_mut(&document) else { return Ok(News::Nothing) };
        let desk = Rc::clone(&self.desk);
        match command {
            "http-send" => {
                let order = key.and_then(|key| page.order(key)).ok_or(NO_REQUEST)?;
                return Ok(News::Work(Box::pin(async move {
                    let ready = desk.values.prepare(order, &desk.calls, &desk.questions).await;
                    match ready {
                        Ok(Some(ready)) => Done::Ready(document, Box::new(ready)),
                        Ok(None) => Done::Canceled,
                        Err(reason) => Done::Said(reason),
                    }
                })));
            }
            "http-stop" => {
                if !page.stop(key) {
                    return Err("No request is running");
                }
            }
            "http-fold" => {
                if !page.fold(key.ok_or(NO_REQUEST)?) {
                    return Err(NO_RESPONSE);
                }
            }
            "http-response" => {
                let key = key.ok_or(NO_REQUEST)?;
                page.arrived(key).ok_or(NO_RESPONSE)?;
                self.turn(document, key, true);
            }
            "http-forget" => {
                let key = key.ok_or(NO_REQUEST)?;
                let order = page.order(key).ok_or(NO_REQUEST)?;
                let used = page.vaults(key).to_vec();
                return Ok(News::Work(Box::pin(async move {
                    match desk.values.forget(order, &used, &desk.calls).await {
                        Ok(names) if names.is_empty() => {
                            Done::Said("This request does not have hidden values".into())
                        }
                        Ok(names) => Done::Said(format!("Removed {}", names.join(" and "))),
                        Err(reason) => Done::Said(reason),
                    }
                })));
            }
            _ => {}
        }
        Ok(News::Nothing)
    }

    /// Continues after the work of a command.
    fn end(&mut self, done: Done) -> News {
        match done {
            Done::Ready(document, ready) => return self.start(document, *ready),
            Done::Canceled => {}
            Done::Said(text) => self.tell(FromPlugin::Say(text)),
        }
        News::Nothing
    }

    /// Sends a request, unless its text is gone.
    fn start(&mut self, document: DocumentId, ready: Ready) -> News {
        let Some(page) = self.pages.get_mut(&document) else { return News::Nothing };
        let Ready { key, message, masks, vaults, outline, title, mut notes, time } = ready;
        self.last += 1;
        let number = self.last;
        let (stop, stopped) = oneshot::channel();
        let has_secret = !vaults.is_empty();
        page.start(key, Running { number, outline, stop }, vaults);
        self.reveal(document, key);
        let desk = Rc::clone(&self.desk);
        News::Request(Box::pin(async move {
            let start = Instant::now();
            let limits = Limits { time, body: LARGEST_BODY };
            let end = select! {
                _ = stopped => End::Stopped,
                result = send(&desk.calls, &message, limits) => match result {
                    Ok(response) => {
                        if has_secret && matches!(response.code, 401 | 403) {
                            notes.push(REFUSED);
                        }
                        End::Response(Shown::new(response, &masks))
                    }
                    Err(reason) => End::Failed(masks.hide(&reason)),
                },
            };
            let arrived = Arrived { number, title, time: start.elapsed(), notes, end };
            Finished { document, key, number, arrived }
        }))
    }

    /// Scrolls to the response of a request, as soon as it is there.
    fn reveal(&mut self, document: DocumentId, key: Key) {
        let block = Page::block(key);
        self.show();
        self.tell(FromPlugin::Reveal { document, block });
    }

    fn finish(&mut self, Finished { document, key, number, arrived }: Finished) {
        let page = self.pages.get_mut(&document);
        if !page.is_some_and(|page| page.finish(key, number, arrived)) {
            return;
        }
        self.limit(number);
        if self.pane.is_some() {
            self.turn(document, key, false);
        }
    }

    /// Removes the oldest responses if all of them together are too large. The one with the number
    /// `newest` stays.
    fn limit(&mut self, newest: u64) {
        let mut all: Vec<_> = self.pages.values_mut().flat_map(Page::all_arrived).collect();
        all.sort_by_key(|arrived| arrived.number);
        let mut weight: usize = all.iter().map(|arrived| arrived.weight()).sum();
        for arrived in all.into_iter().filter(|arrived| arrived.number != newest) {
            if weight <= MOST {
                break;
            }
            weight -= arrived.weight();
            arrived.end = End::Removed;
        }
    }

    /// Shows the response to another request in the pane.
    fn turn(&mut self, document: DocumentId, key: Key, is_new: bool) {
        let mirror = self.pane.take().map_or_default(|pane| pane.mirror);
        self.pane =
            Some(Pane { document, key, mirror, has_changed: true, is_new, is_turned: true });
    }

    /// Sends everything that has changed.
    fn show(&mut self) {
        let mut messages = Vec::new();
        let [width, room] = self.widths;
        for (document, page) in &mut self.pages {
            if page.has_changed {
                messages.extend(page.show(*document, width));
                if let Some(pane) = self.pane.as_mut().filter(|pane| pane.document == *document) {
                    pane.has_changed = true;
                }
            }
        }
        if let Some(pane) = &mut self.pane {
            let page = self.pages.get(&pane.document);
            match page.and_then(|page| page.arrived(pane.key)) {
                Some((arrived, is_old)) if pane.has_changed => {
                    messages.extend(pane.show(arrived, is_old, room));
                }
                Some(_) => {}
                None => {
                    messages.push(FromPlugin::Close { view: RESPONSE });
                    self.pane = None;
                }
            }
        }
        for message in messages {
            self.tell(message);
        }
    }
}

impl Pane {
    fn show(&mut self, arrived: &Arrived, is_old: bool, width: usize) -> Vec<FromPlugin> {
        self.has_changed = false;
        let view = View {
            id: RESPONSE,
            name: "*response*".into(),
            kind: "response".into(),
            status: String::new(),
            is_unfinished: false,
            lines: arrived.page(width, is_old),
            input: None,
        };
        let messages = self.mirror.update(view).into_iter().map(|message| match message {
            FromPlugin::Open(view) => FromPlugin::OpenBelow(view),
            message => message,
        });
        let mut messages: Vec<_> = messages.collect();
        if std::mem::take(&mut self.is_turned) {
            messages.push(FromPlugin::Point { view: RESPONSE, line: 0, cell: 0 });
        }
        if std::mem::take(&mut self.is_new) {
            messages.push(FromPlugin::Show { view: RESPONSE });
        }
        messages
    }
}
