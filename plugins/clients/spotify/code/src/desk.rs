//! The plugin between the editor and Spotify. Separate loops run next to each other for the messages of the
//! editor, the commands to the player, its state, and each thing that loads later. So a slow answer never
//! stops a key.

mod commands;
mod search;
mod sign_in;
mod workers;

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::pin::Pin;
use std::time::Duration;

use text_editor_interface::{
    Calls, FromPlugin, Mirror, Questions, Secret, ToPlugin, View, ViewId, cell,
};
use tokio::select;
use tokio::sync::Notify;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::time::Instant;

use crate::account;
use crate::api::{Action, Api, Failure, Servers};
use crate::cover::Shown as Cover;
use crate::logo;
use crate::player::Player;
use crate::redirect::Listener;
use crate::sign_in::Attempt;
use crate::view::{Item, LIST, List, NOW, Now, SETUP, Setup, Shelf, Step, show_list};

/// The age of a state that a window shows again without a new request.
const FRESH: Duration = Duration::from_secs(3);

/// Runs the plugin until the editor closes the connection. A new command replaces the one that still
/// waits for an answer or for the user.
pub async fn run(
    servers: Servers,
    messages: UnboundedReceiver<ToPlugin>,
    editor: UnboundedSender<FromPlugin>,
) {
    let (tasks, waiting) = unbounded_channel();
    let desk = Desk::new(servers, editor, tasks);
    select! {
        biased;
        () = desk.hear(messages, waiting) => {}
        () = account::renew(&desk.api) => {}
        () = desk.act() => {}
        () = desk.watch() => {}
        () = desk.tick() => {}
        () = desk.load_details() => {}
        () = desk.load_pages() => {}
        () = desk.load_cover() => {}
        () = desk.await_code() => {}
    }
}

/// A command for the player that waits for its turn.
#[derive(Clone, Debug)]
struct Order {
    wish: Wish,
    /// The device that the user has selected for this, if none is active.
    device: Option<String>,
    /// Whether the result is a message, because the view can be hidden.
    is_outside: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Wish {
    Do(Action),
    /// Plays or pauses, when the state is not known.
    Toggle,
}

/// Work that needs the user. The loop of the messages runs it like a command.
#[derive(Debug)]
enum Task {
    ChooseDevice(Order),
}

/// The lines of a view that the window shows.
#[derive(Clone, Copy, Debug, Default)]
struct Visible {
    end: u32,
    is_read: bool,
}

struct Desk {
    api: Api,
    questions: Questions,
    editor: UnboundedSender<FromPlugin>,
    tasks: UnboundedSender<Task>,
    /// The width of the window in cells.
    width: Cell<usize>,
    /// The views that are open.
    views: RefCell<BTreeMap<ViewId, Mirror>>,
    /// The views whose cursor is at the first thing.
    placed: RefCell<BTreeSet<ViewId>>,
    /// The views that the window shows.
    visible: RefCell<BTreeMap<ViewId, Visible>>,

    player: RefCell<Player>,
    /// The reason why the state is not up to date.
    problem: RefCell<Option<Failure>>,
    shelf: RefCell<Shelf>,
    list: RefCell<Option<List>>,
    cover: RefCell<Cover>,
    /// Whether the window has the picture with the logo.
    has_logo: Cell<bool>,
    /// The sign-in that waits for the browser.
    attempt: RefCell<Option<Attempt>>,
    listener: RefCell<Option<Listener>>,
    /// The code or the refusal in an address from the user.
    pasted: RefCell<Option<Result<Secret, String>>>,
    step: RefCell<Step>,

    orders: RefCell<VecDeque<Order>>,
    /// The time of the next request for the state.
    due: Cell<Option<Instant>>,
    /// The time of the last state.
    updated: Cell<Option<Instant>>,
    /// The number of sign-ins and sign-outs. An answer for another account is not used.
    session: Cell<u64>,
    /// The number of commands. An answer to a request from before the last one is out of date.
    count: Cell<u64>,
    /// The number of requests since the last command.
    checks: Cell<usize>,
    /// The number of failures since the last state.
    failures: Cell<u32>,
    announces: Cell<bool>,
    is_queue_old: Cell<bool>,
    /// Whether the library was asked about the present track.
    is_saved_known: Cell<bool>,

    ordered: Notify,
    scheduled: Notify,
    ticked: Notify,
    details: Notify,
    scrolled: Notify,
    uncovered: Notify,
    browsing: Notify,
}

type Work<'a> = Pin<Box<dyn Future<Output = Result<(), String>> + 'a>>;

impl Desk {
    fn new(
        servers: Servers,
        editor: UnboundedSender<FromPlugin>,
        tasks: UnboundedSender<Task>,
    ) -> Self {
        Self {
            api: Api::new(Calls::new(editor.clone()), servers),
            questions: Questions::new(editor.clone()),
            editor,
            tasks,
            width: Cell::new(80),
            views: RefCell::default(),
            placed: RefCell::default(),
            visible: RefCell::default(),
            player: RefCell::default(),
            problem: RefCell::default(),
            shelf: RefCell::default(),
            list: RefCell::default(),
            cover: RefCell::default(),
            has_logo: Cell::default(),
            attempt: RefCell::default(),
            listener: RefCell::default(),
            pasted: RefCell::default(),
            step: RefCell::default(),
            orders: RefCell::default(),
            due: Cell::default(),
            updated: Cell::default(),
            session: Cell::default(),
            count: Cell::default(),
            checks: Cell::default(),
            failures: Cell::default(),
            announces: Cell::default(),
            is_queue_old: Cell::new(true),
            is_saved_known: Cell::default(),
            ordered: Notify::new(),
            scheduled: Notify::new(),
            ticked: Notify::new(),
            details: Notify::new(),
            scrolled: Notify::new(),
            uncovered: Notify::new(),
            browsing: Notify::new(),
        }
    }

    /// Handles the messages of the editor until the connection closes.
    async fn hear(
        &self,
        mut messages: UnboundedReceiver<ToPlugin>,
        mut tasks: UnboundedReceiver<Task>,
    ) {
        let mut work: Option<Work<'_>> = None;
        loop {
            let message = select! {
                biased;
                message = messages.recv() => message,
                Some(task) = tasks.recv() => {
                    let Task::ChooseDevice(order) = task;
                    // The user is already in another prompt.
                    if work.is_none() {
                        work = Some(Box::pin(self.choose_device(Some(order))));
                    } else {
                        self.say(Failure::NoDevice.to_string());
                    }
                    continue;
                }
                result = async {
                    match &mut work {
                        Some(work) => work.await,
                        None => std::future::pending().await,
                    }
                }, if work.is_some() => {
                    work = None;
                    if let Err(reason) = result {
                        self.say(reason);
                    }
                    continue;
                }
            };
            let Some(message) = message else { return };
            let message = self.api.calls.receive(message);
            let Some(message) = message.and_then(|message| self.questions.receive(message)) else {
                continue;
            };
            match message {
                ToPlugin::Run { command, place } => work = self.start(command, place),
                message => self.receive(&message),
            }
        }
    }

    fn receive(&self, message: &ToPlugin) {
        match *message {
            ToPlugin::Shown { view, first, end, is_read, .. } => {
                let shown = (end > first).then_some(Visible { end, is_read });
                self.see(view, shown);
            }
            ToPlugin::Closed { view } => {
                self.views.borrow_mut().remove(&view);
                self.see(view, None);
                if view == LIST {
                    self.list.replace(None);
                }
            }
            // Another window has none of the views and of the pictures.
            ToPlugin::Attached { width, .. } => {
                self.width.set(width.into());
                self.cover.borrow_mut().forget();
                self.has_logo.set(false);
                self.uncovered.notify_one();
                self.visible.take();
                for view in self.views.borrow_mut().values_mut() {
                    *view = Mirror::default();
                }
                self.draw_all();
            }
            ToPlugin::Resized { width } => {
                self.width.set(width.into());
                self.draw_all();
            }
            _ => {}
        }
    }

    /// Handles a change of the visible lines. A state that is old is requested again as soon as the user
    /// looks at it, and nothing is requested after that.
    fn see(&self, view: ViewId, shown: Option<Visible>) {
        let old = match shown {
            Some(shown) => self.visible.borrow_mut().insert(view, shown),
            None => self.visible.borrow_mut().remove(&view),
        };
        let is_new = shown.is_some_and(|new| old.is_none_or(|old| new.is_read && !old.is_read));
        if view == NOW || view == LIST {
            let is_hidden = !self.is_visible(NOW) && !self.is_visible(LIST);
            if is_hidden && !self.announces.get() {
                self.due.set(None);
                self.scheduled.notify_one();
            } else if is_new && self.updated.get().is_none_or(|at| at.elapsed() > FRESH) {
                self.schedule(Duration::ZERO);
            } else if is_new {
                self.schedule_next();
                self.details.notify_one();
            }
            self.scrolled.notify_one();
            self.ticked.notify_one();
            self.uncovered.notify_one();
        }
    }

    fn is_visible(&self, view: ViewId) -> bool {
        self.visible.borrow().contains_key(&view)
    }

    fn say(&self, text: String) {
        self.tell(FromPlugin::Say(text));
    }

    fn tell(&self, message: FromPlugin) {
        let _ = self.editor.send(message);
    }

    /// Opens a view, or shows it again.
    fn show(&self, view: ViewId) {
        self.views.borrow_mut().entry(view).or_default();
        self.draw(view);
        self.tell(FromPlugin::Show { view });
    }

    fn close(&self, view: ViewId) {
        if self.views.borrow_mut().remove(&view).is_some() {
            self.visible.borrow_mut().remove(&view);
            self.tell(FromPlugin::Close { view });
        }
    }

    fn draw_all(&self) {
        for view in [NOW, LIST, SETUP] {
            self.draw(view);
        }
    }

    /// Sends the changes of a view to the editor, if the view is open.
    fn draw(&self, id: ViewId) {
        if !self.views.borrow().contains_key(&id) {
            return;
        }
        let Some(view) = self.view(id) else { return };
        let mut views = self.views.borrow_mut();
        let Some(mirror) = views.get_mut(&id) else { return };
        let first = |view: &View| {
            let is_first = |item: Option<u64>| match item.and_then(Item::read) {
                Some(Item::All) => id == LIST,
                Some(item) => {
                    id == NOW && item == Item::Present || matches!(item, Item::Playlist(_))
                }
                None => false,
            };
            view.lines.iter().position(|line| is_first(line.item))
        };
        let line = first(&view).and_then(|line| u32::try_from(line).ok());
        if id != SETUP && !self.has_logo.replace(true) {
            // It is there before the view, so that nothing changes in the view later.
            if let Some(picture) = logo::picture() {
                self.tell(picture);
            }
        }
        let messages = mirror.update(view);
        let mut placed = self.placed.borrow_mut();
        if matches!(&messages[..], [FromPlugin::Open(_)]) {
            placed.remove(&id);
        }
        for message in messages {
            self.tell(message);
        }
        // The first thing can load after the view opens, and the playlists can load before the track.
        let is_track_known = self.player.borrow().is_known() || self.problem.borrow().is_some();
        if let Some(line) = line
            && (id != NOW || is_track_known)
            && placed.insert(id)
        {
            self.tell(FromPlugin::Go { view: id, line, cell: cell(2) });
        }
    }

    fn view(&self, id: ViewId) -> Option<View> {
        let width = self.width.get();
        let player = self.player.borrow();
        match id {
            NOW => {
                let now = Now {
                    player: &player,
                    shelf: &self.shelf.borrow(),
                    cover: self.cover.borrow().place(),
                    problem: self.problem.borrow().as_ref().map(ToString::to_string),
                    time: Instant::now(),
                };
                Some(now.view(width))
            }
            LIST => {
                let list = self.list.borrow();
                let present = player.track().and_then(|track| track.uri.as_ref());
                Some(show_list(list.as_ref()?, present, width))
            }
            SETUP => {
                let client = self.api.account.client();
                let step = self.step.borrow();
                Some(Setup { client: client.as_deref(), step: &step }.view(width))
            }
            _ => None,
        }
    }
}
