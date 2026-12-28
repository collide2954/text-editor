//! The commands of the plugin and its views.

mod ci;
mod list;
mod sheet;
mod thread;

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::future::poll_fn;
use std::pin::{Pin, pin};
use std::rc::Rc;
use std::task::Poll;
use std::time::Duration;

use serde_json::json;
use text_editor_interface::clock::Clock;
use text_editor_interface::http::Url;
use text_editor_interface::text::plain_name;
use text_editor_interface::{
    Answer, Call, Calls, Choice, Form, FromPlugin, Input, Line, Outcome as Reply, Piece, Place,
    Project, Questions, ToPlugin, Tone, View, ViewId, path,
};
use tokio::sync::Notify;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};
use tokio::time::sleep;
use tokio::{select, try_join};

use crate::api::{Api, Page};
use crate::model::{
    Comment, Entry, Found, Issue, Jobs, Outcome, Pull, Review, Run, Runs, duration,
};
use crate::{Log, Repository, branch, remotes};
use ci::{Ci, Watched, page, runs};
use list::{Filter, Kind, List, Query, Row};
use sheet::Sheet;
use thread::{Contents, Known, Post, Thread};

/// The view with the text of a new issue.
const DRAFT: ViewId = ViewId(4);
/// The first view of an issue or a pull request. Each one has its own, with an own input.
const FIRST_THREAD: u32 = 10;
/// The file with the earlier answers to the prompt for a repository.
const TYPED: &str = "repositories.json";
const MOST_TYPED: usize = 50;
/// The time before a message says that a request takes long.
const PATIENCE: Duration = Duration::from_secs(1);
/// The number of issues that one step adds to a list, if there are more.
const ISSUES: usize = 30;
/// The maximum number of requests for one step of a list of issues.
const MOST_PARTS: usize = 5;

const NO_ENTRY: &str = "The cursor is not at an entry";
const LOADING: &str = "The content is still loading";
const DIFF: &str = "application/vnd.github.diff";
const LOG: &str = "application/vnd.github+json";

type Work<'a> = Pin<Box<dyn Future<Output = ()> + 'a>>;

/// A change on GitHub. A later command does not stop it.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Order {
    Comment { view: ViewId, text: String },
    SetState { view: ViewId, state: &'static str },
    Create { text: String },
    Rerun { repository: Repository, id: u64 },
    Cancel { repository: Repository, id: u64 },
}

/// Runs the plugin until the editor closes the connection. A new command that reads something or waits
/// for an answer replaces the one before it.
pub async fn run(
    clock: Clock,
    mut messages: UnboundedReceiver<ToPlugin>,
    editor: UnboundedSender<FromPlugin>,
) {
    let desk = Desk::new(clock, editor);
    let mut reading: Option<Work<'_>> = None;
    let mut sending: Vec<Work<'_>> = Vec::new();
    let mut watching = pin!(desk.watch());
    loop {
        for order in desk.orders.take() {
            sending.push(Box::pin(desk.fulfill(order)));
            desk.tell([FromPlugin::Unfinished(Some(
                "GitHub has not confirmed a change yet".into(),
            ))]);
        }
        desk.wake.notify_one();
        let message = select! {
            biased;
            message = messages.recv() => message,
            () = async { if let Some(work) = &mut reading { work.await } }, if reading.is_some() => {
                reading = None;
                continue;
            }
            () = any(&mut sending), if !sending.is_empty() => {
                if sending.is_empty() {
                    desk.tell([FromPlugin::Unfinished(None)]);
                }
                continue;
            }
            () = &mut watching => continue,
        };
        let Some(message) = message else { return };
        let message = desk.api.calls.receive(message);
        let Some(message) = message.and_then(|message| desk.questions.receive(message)) else {
            continue;
        };
        let work = match message {
            ToPlugin::RunIn { command, project } => desk.execute(command, None, Some(project)),
            ToPlugin::Run { command, place } => desk.execute(command, place, None),
            message => {
                desk.hear(message);
                continue;
            }
        };
        let mut work: Work<'_> = Box::pin(work);
        // The first part runs at once. Otherwise, a quick second command would replace this one before
        // it has started, and a comment would be lost.
        let is_pending = poll_fn(|context| Poll::Ready(work.as_mut().poll(context).is_pending()));
        if is_pending.await {
            reading = Some(work);
        }
    }
}

/// Waits until one of the futures ends, and removes all that have ended.
async fn any(all: &mut Vec<Work<'_>>) {
    poll_fn(|context| {
        let count = all.len();
        all.retain_mut(|work| work.as_mut().poll(context).is_pending());
        if all.len() < count { Poll::Ready(()) } else { Poll::Pending }
    })
    .await;
}

/// The connection to the editor, and the state of the plugin. No part of it stays borrowed while a
/// request runs.
struct Desk {
    api: Api,
    questions: Questions,
    editor: UnboundedSender<FromPlugin>,
    clock: Rc<Clock>,
    /// The width of the window in cells.
    width: Cell<usize>,
    /// The view that the window shows.
    shown: Cell<Option<ViewId>>,
    list: RefCell<Option<List>>,
    threads: RefCell<Vec<Thread>>,
    next_view: Cell<u32>,
    ci: RefCell<Option<Ci>>,
    sheet: RefCell<Option<Sheet>>,
    draft: RefCell<Option<Draft>>,
    orders: RefCell<Vec<Order>>,
    /// The number of the request that each view without content waits for.
    loading: RefCell<HashMap<ViewId, u32>>,
    requests: Cell<u32>,
    watched: RefCell<Vec<Watched>>,
    /// The number of runs that have ended since the last command.
    ended: Cell<u32>,
    wake: Notify,
}

/// Returns to the earlier content of a view if its request ends without an answer, or if another
/// command replaces it.
struct Undo<'a, F: FnOnce() -> bool> {
    desk: &'a Desk,
    view: ViewId,
    request: u32,
    back: Option<F>,
}

impl<F: FnOnce() -> bool> Drop for Undo<'_, F> {
    fn drop(&mut self) {
        let back = self.back.take().filter(|_| self.desk.ends(self.view, self.request));
        match back.map(|back| back()) {
            Some(true) => self.desk.draw(),
            Some(false) => self.desk.tell([FromPlugin::Close { view: self.view }]),
            None => {}
        }
    }
}

/// An issue that GitHub does not have yet.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Draft {
    repository: Repository,
    title: String,
    is_sending: bool,
}

impl Draft {
    fn view(&self) -> View {
        let line = |text: String, tone| Line {
            pieces: vec![Piece::new(list::INDENT, text, tone)],
            ..Line::default()
        };
        let help = "C-c C-c creates the issue, and C-c C-k discards it.";
        View {
            id: DRAFT,
            name: "*new issue*".into(),
            kind: "github-draft".into(),
            status: format!("new issue in {}", self.repository),
            is_unfinished: self.is_sending,
            lines: vec![
                line(help.into(), Tone::Quiet),
                Line::default(),
                line(plain_name(&self.title), Tone::Head),
                Line::default(),
            ],
            input: Some(Input { prompt: String::new(), text: String::new() }),
        }
    }
}

impl Desk {
    fn new(clock: Clock, editor: UnboundedSender<FromPlugin>) -> Self {
        let clock = Rc::new(clock);
        Self {
            api: Api::new(Calls::new(editor.clone()), Rc::clone(&clock)),
            questions: Questions::new(editor.clone()),
            editor,
            clock,
            width: Cell::new(80),
            shown: Cell::new(None),
            list: RefCell::default(),
            threads: RefCell::default(),
            next_view: Cell::new(FIRST_THREAD),
            ci: RefCell::default(),
            sheet: RefCell::default(),
            draft: RefCell::default(),
            orders: RefCell::default(),
            loading: RefCell::default(),
            requests: Cell::new(0),
            watched: RefCell::default(),
            ended: Cell::new(0),
            wake: Notify::new(),
        }
    }

    fn say(&self, text: impl Into<String>) {
        self.tell([FromPlugin::Say(text.into())]);
    }

    fn tell(&self, messages: impl IntoIterator<Item = FromPlugin>) {
        for message in messages {
            let _ = self.editor.send(message);
        }
    }

    /// Handles a message that is not a command.
    fn hear(&self, message: ToPlugin) {
        match message {
            // Another window has none of the views.
            ToPlugin::Attached { zone, width } => {
                self.clock.set_zone(&zone);
                self.width.set(width.into());
                self.shown.set(None);
                self.list.borrow_mut().iter_mut().for_each(List::forget);
                self.threads.borrow_mut().iter_mut().for_each(Thread::forget);
                self.ci.borrow_mut().iter_mut().for_each(Ci::forget);
                self.sheet.borrow_mut().iter_mut().for_each(Sheet::forget);
                self.tell(self.draft.borrow().iter().map(|draft| FromPlugin::Open(draft.view())));
                self.draw();
            }
            ToPlugin::Resized { width } => {
                self.width.set(width.into());
                self.draw();
            }
            ToPlugin::Shown { view, first, end, .. } => {
                if first < end {
                    self.shown.set(Some(view));
                } else if self.shown.get() == Some(view) {
                    self.shown.set(None);
                }
            }
            ToPlugin::Closed { view } => {
                self.loading.borrow_mut().remove(&view);
                match view {
                    list::VIEW => drop(self.list.take()),
                    ci::VIEW => drop(self.ci.take()),
                    sheet::VIEW => drop(self.sheet.take()),
                    DRAFT => drop(self.draft.take()),
                    view => self.threads.borrow_mut().retain(|thread| thread.view != view),
                }
            }
            _ => {}
        }
    }

    /// Brings all views to the present state.
    fn draw(&self) {
        let (clock, width) = (&self.clock, self.width.get());
        let mut messages = Vec::new();
        messages.extend(self.list.borrow_mut().iter_mut().flat_map(|own| own.draw(clock, width)));
        messages
            .extend(self.threads.borrow_mut().iter_mut().flat_map(|own| own.draw(clock, width)));
        messages.extend(self.ci.borrow_mut().iter_mut().flat_map(|own| own.draw(clock, width)));
        messages.extend(self.sheet.borrow_mut().iter_mut().flat_map(|own| own.draw(width)));
        self.tell(messages);
    }

    /// Draws the views, and shows one of them.
    fn show(&self, view: ViewId) {
        self.draw();
        self.tell([FromPlugin::Show { view }]);
    }

    /// Runs a command, and shows the reason if it fails.
    async fn execute(&self, command: String, place: Option<Place>, project: Option<Project>) {
        if self.ended.take() > 0 {
            self.tell([FromPlugin::Count(0)]);
        }
        let work = async {
            match (project, place) {
                (Some(project), _) => self.start(&command, &project).await,
                (None, Some(place)) => self.follow(&command, &place).await,
                (None, None) => self.follow_anywhere(&command).await,
            }
        };
        if let Err(reason) = work.await {
            self.say(reason);
        }
    }

    /// Waits for a request, and says so until its end if it takes long.
    async fn patient<T>(&self, work: impl Future<Output = Result<T, String>>) -> Result<T, String> {
        let mut work = pin!(work);
        select! {
            biased;
            result = &mut work => return result,
            () = sleep(PATIENCE) => self.say("Waiting for GitHub"),
        }
        let result = work.await;
        if result.is_ok() {
            self.say("");
        }
        result
    }

    /// Shows a view without its content, and waits for that. Returns `None` if the user closes the view
    /// before. If there is no answer, `back` returns to the earlier content, or returns `false` if the
    /// view had none.
    async fn load<T>(
        &self,
        view: ViewId,
        work: impl Future<Output = Result<T, String>>,
        back: impl FnOnce() -> bool,
    ) -> Result<Option<T>, String> {
        let request = self.requests.get().wrapping_add(1);
        self.requests.set(request);
        self.loading.borrow_mut().insert(view, request);
        self.show(view);
        let _undo = Undo { desk: self, view, request, back: Some(back) };
        let content = work.await?;
        Ok(self.ends(view, request).then_some(content))
    }

    /// Ends the waiting of a view, unless it has ended before or waits for a later request.
    fn ends(&self, view: ViewId, request: u32) -> bool {
        let mut loading = self.loading.borrow_mut();
        let is_own = loading.get(&view) == Some(&request);
        if is_own {
            loading.remove(&view);
        }
        is_own
    }

    /// Runs a command for the project of the current file.
    async fn start(&self, command: &str, project: &Project) -> Result<(), String> {
        let Some((repository, branch)) = self.repository_of(project).await? else { return Ok(()) };
        let kind = match command {
            "github-issues" => Kind::Issues,
            "github-runs" => Kind::Runs,
            "github-watch" => return self.watch_branch(repository, branch).await,
            _ => Kind::Pulls,
        };
        self.open_list(Query::new(repository, kind)).await
    }

    /// Runs a command that does not depend on a view or a project.
    async fn follow_anywhere(&self, command: &str) -> Result<(), String> {
        match command {
            "github-repository" => {
                let Some(repository) = self.ask_repository().await? else { return Ok(()) };
                self.open_list(Query::new(repository, Kind::Pulls)).await
            }
            "github-sign-in" => self.sign_in().await,
            "github-sign-out" => {
                self.api.sign_out().await?;
                self.say(
                    "The token is deleted here. On GitHub, it stays valid until you delete it",
                );
                Ok(())
            }
            _ => Ok(()),
        }
    }

    /// Runs a command in one of the views.
    async fn follow(&self, command: &str, place: &Place) -> Result<(), String> {
        match place.view {
            list::VIEW => self.follow_in_list(command, place).await,
            ci::VIEW => self.follow_in_run(command, place).await,
            sheet::VIEW => {
                self.follow_in_sheet(command, place);
                Ok(())
            }
            DRAFT => self.follow_in_draft(command, place),
            view if view.0 >= FIRST_THREAD => self.follow_in_thread(command, place).await,
            // A command without a view gets the place of the cursor in any view.
            _ => self.follow_anywhere(command).await,
        }
    }

    // The repository.

    async fn read(&self, folder: &str, name: &str) -> Option<String> {
        let path = path::join(folder, name);
        match self.api.calls.call(Call::ReadFile { path }).await {
            Ok(Reply::Content(content)) => String::from_utf8(content).ok(),
            _ => None,
        }
    }

    /// Returns the repository of a project and its current branch. If the project does not name one,
    /// the user can type it.
    async fn repository_of(
        &self,
        project: &Project,
    ) -> Result<Option<(Repository, Option<String>)>, String> {
        let mut folder = Some(project.path.as_str());
        while let Some(own) = folder {
            let git = path::join(own, ".git");
            if let Some(text) = self.read(&git, "config").await {
                if let Some(repository) = remotes(&text).into_iter().next() {
                    let head = self.read(&git, "HEAD").await;
                    let branch = head.as_deref().and_then(branch).map(str::to_owned);
                    return Ok(Some((repository, branch)));
                }
                break;
            }
            folder = path::parent(own).filter(|_| own != project.folder);
        }
        Ok(self.ask_repository().await?.map(|repository| (repository, None)))
    }

    /// Requests the name of a repository from the user.
    async fn ask_repository(&self) -> Result<Option<Repository>, String> {
        let loaded = self.api.calls.call(Call::Load { name: TYPED.into() }).await;
        let mut earlier: Vec<String> = match loaded {
            Ok(Reply::Loaded(Some(content))) => {
                serde_json::from_slice(&content).unwrap_or_default()
            }
            _ => Vec::new(),
        };
        let form = Form::Recall { earlier: earlier.clone() };
        let answer = self.questions.ask("Repository (owner/name): ".into(), form).await;
        let Some(Answer::Text(text)) =
            answer.filter(|answer| *answer != Answer::Text(String::new()))
        else {
            return Ok(None);
        };
        let repository = Repository::read(&text).ok_or("Type a name such as rust-lang/rust")?;
        earlier.retain(|other| *other != repository.to_string());
        earlier.push(repository.to_string());
        earlier.drain(..earlier.len().saturating_sub(MOST_TYPED));
        if let Ok(content) = serde_json::to_vec(&earlier) {
            self.api.calls.send(Call::Save { name: TYPED.into(), content });
        }
        Ok(Some(repository))
    }

    async fn sign_in(&self) -> Result<(), String> {
        const HAVE: &str = "Enter a token";
        const OWN: &str = "Create a token for your repositories";
        const ALL: &str = "Create a token for all repositories";
        let choice = |name: &str, help: &str| Choice {
            name: name.into(),
            detail: String::new(),
            help: help.into(),
        };
        let choices = vec![
            choice(HAVE, "type or paste it"),
            choice(OWN, "opens the browser, with only the rights that this plugin uses"),
            choice(ALL, "opens the browser, also for comments in repositories of other people"),
        ];
        let answer = self.questions.ask("GitHub token: ".into(), Form::Choice { choices }).await;
        let Some(Answer::Text(name)) = answer else { return Ok(()) };
        let page = match name.as_str() {
            OWN => Some(
                "https://github.com/settings/personal-access-tokens/new?name=text-editor\
                 &description=Issues%2C+pull+requests+and+CI+runs+in+the+editor\
                 &issues=write&pull_requests=write&actions=write",
            ),
            ALL => {
                Some("https://github.com/settings/tokens/new?description=text-editor&scopes=repo")
            }
            _ => None,
        };
        self.tell(page.map(|page| FromPlugin::Browse(page.into())));
        let Some(Answer::Hidden(token)) = self.questions.ask("Token: ".into(), Form::Hidden).await
        else {
            return Ok(());
        };
        let (user, problem) = self.patient(self.api.sign_in(&token)).await?;
        let user = plain_name(&user);
        self.say(match problem {
            None => format!("Signed in to GitHub as {user}"),
            Some(reason) => format!("Signed in as {user} until the editor closes: {reason}"),
        });
        Ok(())
    }

    // The list.

    async fn open_list(&self, query: Query) -> Result<(), String> {
        let is_same = |list: &List| list.query == query && list.rows.is_some();
        let found = if self.list.borrow().as_ref().is_some_and(is_same) {
            Some(self.patient(self.rows(&query, None)).await?)
        } else {
            let earlier = self.list.replace(Some(List::new(query.clone())));
            let back = || {
                let mut earlier = earlier.filter(|list| list.rows.is_some());
                if let Some(earlier) = &mut earlier {
                    earlier.forget();
                }
                let is_back = earlier.is_some();
                self.list.replace(earlier);
                is_back
            };
            self.load(list::VIEW, self.rows(&query, None), back).await?
        };
        let Some((rows, next)) = found else { return Ok(()) };
        if let Some(list) = self.list.borrow_mut().as_mut().filter(|list| list.query == query) {
            list.fill(rows, next);
        }
        self.draw();
        Ok(())
    }

    /// Returns the rows of a list from the start, or from the address of a later part.
    async fn rows(
        &self,
        query: &Query,
        next: Option<Url>,
    ) -> Result<(Vec<Row>, Option<Url>), String> {
        let Query { repository, kind, filter, search } = query;
        let state = match filter {
            Filter::Open => "open",
            Filter::Closed => "closed",
            Filter::All | Filter::Failed => "all",
        };
        let base = format!("/repos/{repository}");
        let order = [("state", state), ("sort", "updated"), ("direction", "desc")];
        let thread = |issue: Issue| Row::Thread(issue.entry());
        if *kind == Kind::Runs {
            let all = [("per_page", "30"), ("status", "failure")];
            let query = if *filter == Filter::Failed { &all[..] } else { &all[..1] };
            let url = next.map_or_else(|| runs(repository, query), Ok)?;
            let Page { content, next } = self.api.page::<Runs>(url).await?;
            return Ok((content.workflow_runs.into_iter().map(Row::Run).collect(), next));
        }
        if !search.is_empty() {
            let kind = if *kind == Kind::Pulls { "pr" } else { "issue" };
            let state = if state == "all" { String::new() } else { format!(" is:{state}") };
            let words = format!("repo:{repository} is:{kind}{state} {search}");
            let query = [("q", words.as_str()), ("per_page", "50")];
            let url = next.map_or_else(|| Api::url("/search/issues", &query), Ok)?;
            let Page { content, next } = self.api.page::<Found>(url).await?;
            return Ok((content.items.into_iter().map(thread).collect(), next));
        }
        if *kind == Kind::Pulls {
            let query = [&order[..], &[("per_page", "50")]].concat();
            let url = next.map_or_else(|| Api::url(&format!("{base}/pulls"), &query), Ok)?;
            let Page { content, next } = self.api.page::<Vec<Pull>>(url).await?;
            let row = |pull: Pull| Row::Thread(pull.entry());
            return Ok((content.into_iter().map(row).collect(), next));
        }
        // This list also has the pull requests, so a part of it can have few issues.
        let query = [&order[..], &[("per_page", "100")]].concat();
        let mut url = next.map_or_else(|| Api::url(&format!("{base}/issues"), &query), Ok)?;
        let mut rows = Vec::new();
        for part in 1.. {
            let Page { content, next } = self.api.page::<Vec<Issue>>(url).await?;
            let own = content.into_iter().filter(|issue| issue.pull_request.is_none());
            rows.extend(own.map(thread));
            match next {
                Some(next) if rows.len() < ISSUES && part < MOST_PARTS => url = next,
                next => return Ok((rows, next)),
            }
        }
        Ok((rows, None))
    }

    async fn follow_in_list(&self, command: &str, place: &Place) -> Result<(), String> {
        let (mut query, row, next, is_waiting) = {
            let list = self.list.borrow();
            let Some(list) = list.as_ref() else { return Ok(()) };
            let row = list.row(place.item).cloned();
            (list.query.clone(), row, list.next.clone(), list.rows.is_none())
        };
        let repository = query.repository.clone();
        match command {
            "github-open" => match row.ok_or(NO_ENTRY)? {
                Row::Thread(Entry { number, title, .. }) => {
                    let known = Known { number, title, is_pull: query.kind == Kind::Pulls };
                    self.open_thread(repository, known).await
                }
                Row::Run(run) => self.open_run(repository, run).await,
            },
            "github-show-pull-requests" => {
                self.open_list(Query::new(repository, Kind::Pulls)).await
            }
            "github-show-issues" => self.open_list(Query::new(repository, Kind::Issues)).await,
            "github-show-runs" => self.open_list(Query::new(repository, Kind::Runs)).await,
            "github-refresh" => self.open_list(query).await,
            "github-state" => {
                query.filter = query.filter.next(query.kind);
                self.open_list(query).await
            }
            "github-search" => {
                if query.kind == Kind::Runs {
                    return Err("GitHub can only search in issues and pull requests".into());
                }
                let label = format!("Search in {}: ", query.kind.name());
                let form = Form::Text { initial: query.search.clone() };
                let Some(Answer::Text(text)) = self.questions.ask(label, form).await else {
                    return Ok(());
                };
                query.search = text.trim().to_owned();
                self.open_list(query).await
            }
            "github-more" if is_waiting => Err(LOADING.into()),
            "github-more" => self.add_rows(query, next.ok_or("The list is complete")?).await,
            "github-number" => {
                let form = Form::Text { initial: String::new() };
                let Some(Answer::Text(text)) = self.questions.ask("Number: ".into(), form).await
                else {
                    return Ok(());
                };
                let number = text.trim().trim_start_matches('#').parse();
                let number = number.map_err(|_| "This is not a number")?;
                let known =
                    Known { number, title: String::new(), is_pull: query.kind == Kind::Pulls };
                self.open_thread(repository, known).await
            }
            "github-new-issue" => self.write_issue(repository).await,
            "github-browse" => {
                let page = match row.ok_or(NO_ENTRY)? {
                    Row::Thread(entry) => thread_page(&repository, entry.number),
                    Row::Run(run) => page(&repository, run.id, None),
                };
                self.tell([FromPlugin::Browse(page)]);
                Ok(())
            }
            "github-watch-run" => match row.ok_or(NO_ENTRY)? {
                Row::Run(run) => {
                    self.watch_run(repository, &run);
                    Ok(())
                }
                Row::Thread(_) => Err("Only a CI run has an end to wait for".into()),
            },
            _ => self.follow_anywhere(command).await,
        }
    }

    async fn add_rows(&self, query: Query, next: Url) -> Result<(), String> {
        let (rows, next) = self.patient(self.rows(&query, Some(next))).await?;
        if let Some(list) = self.list.borrow_mut().as_mut() {
            for row in rows {
                // An entry moves to the next part if a newer one arrives in the meantime.
                if list.row(Some(row.item())).is_none() {
                    list.rows.get_or_insert_default().push(row);
                }
            }
            list.next = next;
        }
        self.draw();
        Ok(())
    }

    // Issues and pull requests.

    async fn read_thread(&self, repository: &Repository, number: u64) -> Result<Contents, String> {
        let base = format!("/repos/{repository}/issues/{number}");
        let comments = format!("{base}/comments");
        let (issue, comments) =
            try_join!(self.api.get::<Issue>(&base, &[]), self.api.all::<Comment>(&comments))?;
        let is_pull = issue.pull_request.is_some();
        let mut contents = Contents::new(issue, comments);
        if is_pull {
            let base = format!("/repos/{repository}/pulls/{number}");
            let (reviews, remarks) = (format!("{base}/reviews"), format!("{base}/comments"));
            let (pull, reviews, remarks) = try_join!(
                self.api.get::<Pull>(&base, &[]),
                self.api.all::<Review>(&reviews),
                self.api.all::<Comment>(&remarks),
            )?;
            // A token can lack the right to read the runs. The rest is useful without them.
            contents.runs = self.runs_of(repository, &pull.head.sha).await.unwrap_or_default();
            // GitHub returns the newest run first. It replaces the earlier ones of the same workflow.
            let mut seen = HashSet::new();
            contents.runs.retain(|run| seen.insert((run.workflow().to_owned(), run.event.clone())));
            contents.add_pull(pull, reviews, remarks);
        }
        Ok(contents)
    }

    /// Returns the CI runs of a commit.
    async fn runs_of(&self, repository: &Repository, commit: &str) -> Result<Vec<Run>, String> {
        let url = runs(repository, &[("head_sha", commit), ("per_page", "50")])?;
        Ok(self.api.page::<Runs>(url).await?.content.workflow_runs)
    }

    async fn open_thread(&self, repository: Repository, known: Known) -> Result<(), String> {
        let number = known.number;
        let has_contents = self
            .threads
            .borrow()
            .iter()
            .any(|own| own.is(&repository, number) && own.contents.is_some());
        let view = self.keep_thread(repository.clone(), known);
        let work = self.read_thread(&repository, number);
        let contents = if has_contents {
            Some(self.patient(work).await?)
        } else {
            let back = || {
                self.threads.borrow_mut().retain(|thread| thread.view != view);
                false
            };
            self.load(view, work, back).await?
        };
        if let Some(contents) = contents {
            self.change_thread(view, |thread| thread.fill(contents));
            self.draw();
            if has_contents {
                self.tell([FromPlugin::Show { view }]);
            }
        }
        Ok(())
    }

    /// Returns the view of a thread, and adds the thread if it is not open.
    fn keep_thread(&self, repository: Repository, known: Known) -> ViewId {
        let mut threads = self.threads.borrow_mut();
        if let Some(thread) = threads.iter().find(|own| own.is(&repository, known.number)) {
            return thread.view;
        }
        let view = ViewId(self.next_view.get());
        self.next_view.set(view.0 + 1);
        threads.push(Thread::new(view, repository, known));
        view
    }

    /// Changes an open thread, if the user has not closed its view.
    fn change_thread(&self, view: ViewId, change: impl FnOnce(&mut Thread)) {
        if let Some(thread) = self.threads.borrow_mut().iter_mut().find(|own| own.view == view) {
            change(thread);
        }
    }

    async fn follow_in_thread(&self, command: &str, place: &Place) -> Result<(), String> {
        let found = {
            let threads = self.threads.borrow();
            let thread = threads.iter().find(|thread| thread.view == place.view);
            thread.map(|thread| {
                let contents = thread.contents.clone();
                (thread.repository.clone(), thread.known.clone(), contents, thread.is_sending)
            })
        };
        let Some((repository, known, contents, is_sending)) = found else { return Ok(()) };
        let number = known.number;
        match command {
            "github-comment" => {
                let text = place.input.clone().unwrap_or_default();
                if is_sending {
                    return Err("The last comment is still on its way".into());
                }
                if text.trim().is_empty() {
                    return Err("The comment is empty".into());
                }
                self.change_thread(place.view, |thread| thread.is_sending = true);
                self.draw();
                self.orders.borrow_mut().push(Order::Comment { view: place.view, text });
                Ok(())
            }
            "github-close" => {
                let state = contents.ok_or(LOADING)?.issue.state();
                if state == crate::model::State::Merged {
                    return Err("The pull request is already merged".into());
                }
                let (verb, state) =
                    if state.is_open() { ("Close", "closed") } else { ("Open", "open") };
                let again = if state == "open" { " again" } else { "" };
                let question = format!("{verb} {repository}#{number}{again}?");
                if self.agrees(question).await {
                    self.orders.borrow_mut().push(Order::SetState { view: place.view, state });
                }
                Ok(())
            }
            "github-reload" => self.open_thread(repository, known).await,
            "github-browse-thread" => {
                self.tell([FromPlugin::Browse(thread_page(&repository, number))]);
                Ok(())
            }
            "github-diff" | "github-checks" if !known.is_pull => {
                Err("This is an issue, not a pull request".into())
            }
            "github-diff" => {
                let path = format!("/repos/{repository}/pulls/{number}");
                let url = format!("{}/files", thread_page(&repository, number));
                let name = format!("{repository}#{number}");
                let sheet = Sheet::waiting(&name, url.clone(), false);
                let read = |text: String| Sheet::diff(&name, url, &text);
                self.open_sheet(sheet, self.api.text(&path, DIFF), read).await
            }
            "github-checks" => {
                let commit = contents.ok_or(LOADING)?.pull.map_or_default(|pull| pull.head.sha);
                let runs = self.patient(self.runs_of(&repository, &commit)).await?;
                match runs.as_slice() {
                    [] => Err("The last commit does not have a CI run".into()),
                    [run] => self.open_run(repository, run.clone()).await,
                    _ => {
                        let name = |run: &Run| plain_name(run.workflow());
                        let mut choices: Vec<Choice> = Vec::new();
                        for run in &runs {
                            let mut name = name(run);
                            // Two runs of one workflow differ only by their ID.
                            if choices.iter().any(|other| other.name == name) {
                                name = format!("{name} {}", run.id);
                            }
                            let detail = run.outcome().name().into();
                            choices.push(Choice { name, detail, help: run.event.clone() });
                        }
                        let form = Form::Choice { choices: choices.clone() };
                        let answer = self.questions.ask("CI run: ".into(), form).await;
                        let Some(Answer::Text(name)) = answer else { return Ok(()) };
                        let index = choices.iter().position(|choice| choice.name == name);
                        let run = index.and_then(|index| runs.get(index)).ok_or(NO_ENTRY)?;
                        self.open_run(repository, run.clone()).await
                    }
                }
            }
            _ => self.follow_anywhere(command).await,
        }
    }

    async fn agrees(&self, question: String) -> bool {
        self.questions.ask(question, Form::Confirmation).await == Some(Answer::Confirmed(true))
    }

    async fn write_issue(&self, repository: Repository) -> Result<(), String> {
        if self.draft.borrow().is_some() {
            self.tell([FromPlugin::Show { view: DRAFT }]);
            return Err("This issue is not created yet. C-c C-k discards it".into());
        }
        let form = Form::Text { initial: String::new() };
        let answer = self.questions.ask("Title of the issue: ".into(), form).await;
        let Some(Answer::Text(title)) = answer else { return Ok(()) };
        let title = title.trim().to_owned();
        if title.is_empty() {
            return Err("An issue needs a title".into());
        }
        let draft = Draft { repository, title, is_sending: false };
        self.tell([FromPlugin::Open(draft.view()), FromPlugin::Show { view: DRAFT }]);
        self.draft.replace(Some(draft));
        Ok(())
    }

    fn follow_in_draft(&self, command: &str, place: &Place) -> Result<(), String> {
        let text = place.input.clone().unwrap_or_default();
        let mut draft = self.draft.borrow_mut();
        let Some(own) = draft.as_mut() else { return Ok(()) };
        if own.is_sending {
            return Err("The issue is still on its way".into());
        }
        match command {
            "github-create" => {
                own.is_sending = true;
                self.orders.borrow_mut().push(Order::Create { text });
            }
            "github-discard" => {
                *draft = None;
                drop(draft);
                self.clear(DRAFT, text);
                self.tell([FromPlugin::Close { view: DRAFT }]);
            }
            _ => {}
        }
        Ok(())
    }

    /// Removes the text of an input after GitHub has it, unless it has changed since then.
    fn clear(&self, view: ViewId, text: String) {
        self.tell([FromPlugin::Edit { view, old: text, new: String::new(), cursor: None }]);
    }

    // CI.

    async fn open_run(&self, repository: Repository, run: Run) -> Result<(), String> {
        let id = run.id;
        let is_same = |ci: &Ci| ci.run.id == id && ci.jobs.is_some();
        let work = self.read_run(&repository, id);
        let has_jobs = self.ci.borrow().as_ref().is_some_and(is_same);
        let found = if has_jobs {
            Some(self.patient(work).await?)
        } else {
            let earlier = self.ci.replace(Some(Ci::new(repository.clone(), run)));
            let back = || {
                let mut earlier = earlier.filter(|ci| ci.jobs.is_some());
                if let Some(earlier) = &mut earlier {
                    earlier.forget();
                }
                let is_back = earlier.is_some();
                self.ci.replace(earlier);
                is_back
            };
            self.load(ci::VIEW, work, back).await?
        };
        let Some((run, jobs)) = found else { return Ok(()) };
        if let Some(ci) = self.ci.borrow_mut().as_mut().filter(|ci| ci.run.id == id) {
            ci.fill(run, jobs);
        }
        self.draw();
        if has_jobs {
            self.tell([FromPlugin::Show { view: ci::VIEW }]);
        }
        Ok(())
    }

    /// Shows a log or a diff. `read` finds its lines in the answer of GitHub.
    async fn open_sheet(
        &self,
        waiting: Sheet,
        work: impl Future<Output = Result<String, String>>,
        read: impl FnOnce(String) -> Sheet,
    ) -> Result<(), String> {
        let earlier = self.sheet.replace(Some(waiting));
        let back = || {
            let mut earlier = earlier.filter(|sheet| !sheet.is_waiting());
            earlier.iter_mut().for_each(Sheet::forget);
            let is_back = earlier.is_some();
            self.sheet.replace(earlier);
            is_back
        };
        let Some(text) = self.load(sheet::VIEW, work, back).await? else { return Ok(()) };
        if let Some(sheet) = self.sheet.borrow_mut().as_mut() {
            sheet.fill(read(text));
        }
        self.draw();
        Ok(())
    }

    async fn read_run(
        &self,
        repository: &Repository,
        id: u64,
    ) -> Result<(Run, Vec<crate::model::Job>), String> {
        let base = format!("/repos/{repository}/actions/runs/{id}");
        let jobs = format!("{base}/jobs");
        let (run, jobs) = try_join!(
            self.api.get::<Run>(&base, &[]),
            self.api.get::<Jobs>(&jobs, &[("per_page", "100")]),
        )?;
        Ok((run, jobs.jobs))
    }

    async fn follow_in_run(&self, command: &str, place: &Place) -> Result<(), String> {
        let (repository, run, job) = {
            let ci = self.ci.borrow();
            let Some(ci) = ci.as_ref() else { return Ok(()) };
            (ci.repository.clone(), ci.run.clone(), ci.job(place.item).cloned())
        };
        match command {
            "github-refresh" => self.open_run(repository, run).await,
            "github-browse" => {
                self.tell([FromPlugin::Browse(page(&repository, run.id, job.map(|job| job.id)))]);
                Ok(())
            }
            "github-watch-run" => {
                self.watch_run(repository, &run);
                Ok(())
            }
            "github-log" => {
                let job = job.ok_or("The cursor is not at a job")?;
                match job.outcome() {
                    Outcome::Waiting | Outcome::Running => {
                        return Err("GitHub has the log after the end of the job".into());
                    }
                    Outcome::Skipped => return Err("The job was skipped, so it lacks a log".into()),
                    _ => {}
                }
                if !self.api.is_signed_in().await {
                    return Err(
                        "GitHub needs a token for a log. M-x github-sign-in adds one".into()
                    );
                }
                let path = format!("/repos/{repository}/actions/jobs/{}/logs", job.id);
                let url = page(&repository, run.id, Some(job.id));
                let name = plain_name(&job.name);
                let sheet = Sheet::waiting(&name, url.clone(), true);
                let read = |text: String| Sheet::log(&name, url, Log::read(&text));
                self.open_sheet(sheet, self.api.text(&path, LOG), read).await
            }
            "github-rerun" => {
                match run.outcome() {
                    outcome if !outcome.is_over() => return Err("The run has not ended yet".into()),
                    Outcome::Passed => return Err("No job of the run has failed".into()),
                    Outcome::Blocked => {
                        return Err("A maintainer must approve the run on GitHub first".into());
                    }
                    _ => {}
                }
                if self.agrees(format!("Run the failed jobs of {} again?", name_of(&run))).await {
                    self.orders.borrow_mut().push(Order::Rerun { repository, id: run.id });
                }
                Ok(())
            }
            "github-cancel" => {
                if run.outcome().is_over() {
                    return Err("The run has already ended".into());
                }
                if self.agrees(format!("Cancel {}?", name_of(&run))).await {
                    self.orders.borrow_mut().push(Order::Cancel { repository, id: run.id });
                }
                Ok(())
            }
            _ => self.follow_anywhere(command).await,
        }
    }

    fn follow_in_sheet(&self, command: &str, place: &Place) {
        let sheet = self.sheet.borrow();
        let Some(sheet) = sheet.as_ref() else { return };
        match command {
            "github-browse" => self.tell([FromPlugin::Browse(sheet.url.clone())]),
            _ if sheet.is_waiting() => {}
            "github-next" | "github-previous" => {
                let is_forward = command == "github-next";
                match sheet.step(place.item, is_forward) {
                    Some(message) => self.tell([message]),
                    None if is_forward => self.say("This is the last one"),
                    None => self.say("This is the first one"),
                }
            }
            _ => {}
        }
    }

    /// Reports the end of all runs of the newest commit of a branch.
    async fn watch_branch(
        &self,
        repository: Repository,
        branch: Option<String>,
    ) -> Result<(), String> {
        let branch = branch.ok_or("Git does not have a current branch here")?;
        let url = runs(&repository, &[("branch", &branch), ("per_page", "50")])?;
        let all = self.patient(self.api.page::<Runs>(url)).await?.content.workflow_runs;
        let branch = plain_name(&branch);
        let first = all.first().ok_or_else(|| format!("{branch} does not have a CI run"))?;
        let active = all.iter().filter(|run| !run.outcome().is_over());
        let active: Vec<_> = active.filter(|run| run.head_sha == first.head_sha).collect();
        if active.is_empty() {
            let result = ended(first.outcome());
            self.say(format!("No CI run of {branch} is active. The last one {result}"));
            return Ok(());
        }
        for run in &active {
            self.add_watched(repository.clone(), run.id);
        }
        let names: Vec<_> = active.iter().map(|run| plain_name(run.workflow())).collect();
        self.say(format!("A message will tell the end of {} on {branch}", names.join(", ")));
        Ok(())
    }

    fn watch_run(&self, repository: Repository, run: &Run) {
        if run.outcome().is_over() {
            self.say(format!("{} {}", name_of(run), ended(run.outcome())));
        } else {
            self.add_watched(repository, run.id);
            self.say(format!("A message will tell the end of {}", name_of(run)));
        }
    }

    fn add_watched(&self, repository: Repository, id: u64) {
        let own = Watched { repository, id };
        let mut watched = self.watched.borrow_mut();
        if !watched.contains(&own) {
            watched.push(own);
        }
    }

    /// Whether a visible view shows a run that continues.
    fn shows_active_run(&self) -> bool {
        match self.shown.get() {
            Some(list::VIEW) => self.list.borrow().as_ref().is_some_and(List::has_active_run),
            Some(ci::VIEW) => {
                self.ci.borrow().as_ref().is_some_and(|ci| !ci.run.outcome().is_over())
            }
            _ => false,
        }
    }

    /// Reads the runs again and again while one of them continues.
    async fn watch(&self) {
        loop {
            if self.watched.borrow().is_empty() && !self.shows_active_run() {
                self.wake.notified().await;
                continue;
            }
            sleep(self.api.pause()).await;
            self.report_ended().await;
            if self.shows_active_run() {
                self.refresh_runs().await;
            }
        }
    }

    /// Reports which of the watched runs have ended. A failed request is repeated after the next pause.
    async fn report_ended(&self) {
        let watched = self.watched.borrow().clone();
        let mut reports = Vec::new();
        for own in watched {
            let path = format!("/repos/{}/actions/runs/{}", own.repository, own.id);
            let Ok(run) = self.api.get::<Run>(&path, &[]).await else { continue };
            let outcome = run.outcome();
            if outcome.is_over() {
                self.watched.borrow_mut().retain(|other| *other != own);
                let time = match outcome {
                    Outcome::Blocked => String::new(),
                    _ => format!(" after {}", duration(run.duration(self.clock.now()))),
                };
                reports.push(format!("{} {}{time}", name_of(&run), ended(outcome)));
            }
        }
        if !reports.is_empty() {
            let count = u32::try_from(reports.len()).unwrap_or(u32::MAX);
            self.ended.set(self.ended.get().saturating_add(count));
            self.tell([FromPlugin::Count(self.ended.get())]);
            self.say(reports.join(". "));
        }
    }

    /// Reads the visible runs again. The next pause follows if this fails.
    async fn refresh_runs(&self) {
        let query = self.list.borrow().as_ref().map(|list| list.query.clone());
        let run = self.ci.borrow().as_ref().map(|ci| (ci.repository.clone(), ci.run.id));
        match (self.shown.get(), query, run) {
            (Some(list::VIEW), Some(query), _) => {
                let Ok((rows, _)) = self.rows(&query, None).await else { return };
                if let Some(list) = self.list.borrow_mut().as_mut().filter(|own| own.query == query)
                    && let Some(own) = &mut list.rows
                {
                    // The later parts of the list stay as they are.
                    let mut rows = rows;
                    own.retain(|old| rows.iter().all(|row| row.item() != old.item()));
                    rows.append(own);
                    *own = rows;
                }
            }
            (Some(ci::VIEW), _, Some((repository, id))) => {
                let Ok((run, jobs)) = self.read_run(&repository, id).await else { return };
                if let Some(ci) = self.ci.borrow_mut().as_mut().filter(|own| own.run.id == id) {
                    ci.fill(run, jobs);
                }
            }
            _ => return,
        }
        self.draw();
    }

    // Changes on GitHub.

    async fn fulfill(&self, order: Order) {
        let result = match order {
            Order::Comment { view, text } => self.send_comment(view, text).await,
            Order::SetState { view, state } => self.set_state(view, state).await,
            Order::Create { text } => self.create_issue(text).await,
            Order::Rerun { repository, id } => {
                let path = format!("/repos/{repository}/actions/runs/{id}/rerun-failed-jobs");
                self.order(&path, repository, id, "The failed jobs run again").await
            }
            Order::Cancel { repository, id } => {
                let path = format!("/repos/{repository}/actions/runs/{id}/cancel");
                self.order(&path, repository, id, "GitHub cancels the run").await
            }
        };
        if let Err(reason) = result {
            self.say(reason);
        }
    }

    async fn send_comment(&self, view: ViewId, text: String) -> Result<(), String> {
        let path = {
            let threads = self.threads.borrow();
            let Some(own) = threads.iter().find(|own| own.view == view) else { return Ok(()) };
            format!("/repos/{}/issues/{}/comments", own.repository, own.number())
        };
        let sent = self.api.change::<Comment>("POST", &path, &json!({ "body": text })).await;
        self.change_thread(view, |thread| thread.is_sending = false);
        let result = sent.map(|comment| {
            self.change_thread(view, |thread| {
                let posts = thread.contents.as_mut().map(|contents| &mut contents.posts);
                if let Some(posts) = posts {
                    posts.push(Post::comment(comment.clone()));
                }
            });
            self.clear(view, text);
            self.say("The comment is on GitHub");
        });
        self.draw();
        result
    }

    async fn set_state(&self, view: ViewId, state: &str) -> Result<(), String> {
        let (path, name) = {
            let threads = self.threads.borrow();
            let Some(own) = threads.iter().find(|own| own.view == view) else { return Ok(()) };
            let name = format!("{}#{}", own.repository, own.number());
            (format!("/repos/{}/issues/{}", own.repository, own.number()), name)
        };
        let issue = self.api.change::<Issue>("PATCH", &path, &json!({ "state": state })).await?;
        self.say(format!("{name} is {}", issue.state().name()));
        self.change_thread(view, |thread| {
            if let Some(contents) = &mut thread.contents {
                contents.issue = issue;
            }
        });
        self.draw();
        Ok(())
    }

    async fn create_issue(&self, text: String) -> Result<(), String> {
        let Some(Draft { repository, title, .. }) = self.draft.borrow().clone() else {
            return Ok(());
        };
        let path = format!("/repos/{repository}/issues");
        let content = json!({ "title": title, "body": text });
        let issue = self.api.change::<Issue>("POST", &path, &content).await;
        let issue = match issue {
            Ok(issue) => issue,
            Err(reason) => {
                if let Some(draft) = self.draft.borrow_mut().as_mut() {
                    draft.is_sending = false;
                }
                return Err(reason);
            }
        };
        self.draft.replace(None);
        self.clear(DRAFT, text);
        self.say(format!("{repository}#{} is created", issue.number));
        let contents = Contents::new(issue, Vec::new());
        let view = self.keep_thread(repository, contents.known());
        self.change_thread(view, |thread| thread.fill(contents));
        self.show(view);
        self.tell([FromPlugin::Close { view: DRAFT }]);
        Ok(())
    }

    /// Sends an order for a run, and reads the run again.
    async fn order(
        &self,
        path: &str,
        repository: Repository,
        id: u64,
        done: &str,
    ) -> Result<(), String> {
        self.api.order(path).await?;
        self.say(done);
        let is_shown = |ci: &Ci| ci.run.id == id;
        if self.ci.borrow().as_ref().is_some_and(is_shown) {
            let (run, jobs) = self.read_run(&repository, id).await?;
            if let Some(ci) = self.ci.borrow_mut().as_mut().filter(|ci| is_shown(ci)) {
                ci.fill(run, jobs);
            }
            self.draw();
        }
        Ok(())
    }
}

fn thread_page(repository: &Repository, number: u64) -> String {
    // GitHub redirects to the pull request if the number is one.
    format!("https://github.com/{repository}/issues/{number}")
}

/// Returns a name such as `CI on main`.
fn name_of(run: &Run) -> String {
    plain_name(&format!("{} on {}", run.workflow(), run.branch()))
}

/// Returns the verb for the end of a run.
const fn ended(outcome: Outcome) -> &'static str {
    match outcome {
        Outcome::Canceled => "was canceled",
        Outcome::Skipped => "was skipped",
        Outcome::Blocked => "needs the approval of a maintainer",
        outcome => outcome.name(),
    }
}

#[cfg(test)]
mod tests {
    /// Returns the keys of a kind of view from the manifest.
    pub fn keys_of(view: &str) -> Vec<String> {
        let manifest = include_str!("../../plugin.toml");
        let commands = manifest.split("[[command]]").skip(1);
        let commands = commands.filter(|text| {
            let views = text.lines().find_map(|line| line.strip_prefix("views = "));
            views.is_some_and(|views| views.contains(&format!("\"{view}\"")))
        });
        let keys = |text: &str| {
            let keys = text.lines().find_map(|line| line.strip_prefix("keys = ")).unwrap_or("[]");
            keys.trim_matches(['[', ']', '"']).to_owned()
        };
        commands.map(keys).collect()
    }
}
