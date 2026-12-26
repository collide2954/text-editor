//! The commands of the plugin.

mod cite;
mod documents;
mod setup;
mod views;

use std::cell::{Cell, RefCell};
use std::pin::Pin;
use std::rc::Rc;

use text_editor_interface::{
    Answer, Call, Calls, Choice, DocumentPlace, Form, FromPlugin, LARGEST_PAGE, LARGEST_PART,
    Outcome, PageFormat, Place, Project, Questions, ToPlugin, ViewId, path,
};
use tokio::select;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};

use crate::Files;
use crate::collection::{Collection, Order};
use documents::Documents;
use setup::Setup;
use views::{LIST, List, PROBLEMS, Views};

const NO_REFERENCE: &str = "The cursor is not at a reference";

/// Runs the plugin until the editor closes the connection. A new command replaces the one that still
/// reads the library or waits for an answer.
pub async fn run(mut messages: UnboundedReceiver<ToPlugin>, editor: UnboundedSender<FromPlugin>) {
    let desk = Desk {
        calls: Calls::new(editor.clone()),
        questions: Questions::new(editor.clone()),
        editor,
        documents: RefCell::default(),
        views: RefCell::default(),
        collection: RefCell::default(),
        setup: RefCell::default(),
        is_new: Cell::new(false),
    };
    let mut work: Option<Pin<Box<dyn Future<Output = ()> + '_>>> = None;
    loop {
        let message = select! {
            biased;
            message = messages.recv() => message,
            () = async { if let Some(work) = &mut work { work.await } }, if work.is_some() => {
                work = None;
                continue;
            }
        };
        let Some(message) = message else { return };
        let message = desk.calls.receive(message);
        let Some(message) = message.and_then(|message| desk.questions.receive(message)) else {
            continue;
        };
        match message {
            ToPlugin::Run { command, place } => {
                // The old work gives up its question before the new one starts.
                drop(work.take());
                work = Some(Box::pin(desk.execute(command, place)));
            }
            ToPlugin::RunAt { place, project, .. } => {
                drop(work.take());
                work = Some(Box::pin(desk.execute_at(place, project)));
            }
            ToPlugin::Document(event) => desk.documents.borrow_mut().receive(event),
            ToPlugin::Closed { view } => desk.views.borrow_mut().close(view),
            ToPlugin::Resized { width } => {
                desk.views.borrow_mut().width = width.into();
                desk.draw();
            }
            // Another window does not have the views yet.
            ToPlugin::Attached { width, .. } => {
                let mut views = desk.views.borrow_mut();
                views.width = width.into();
                desk.tell(views.show_again(desk.collection().as_deref()));
            }
            _ => {}
        }
    }
}

/// The connection to the editor, and the state of the plugin.
struct Desk {
    calls: Calls,
    questions: Questions,
    editor: UnboundedSender<FromPlugin>,
    documents: RefCell<Documents>,
    views: RefCell<Views>,
    /// The library from the last command.
    collection: RefCell<Option<Rc<Collection>>>,
    /// The library that the user has selected, and the keys in the documents.
    setup: RefCell<Option<Setup>>,
    /// Whether the next command reads the library again, even if it looks the same.
    is_new: Cell<bool>,
}

impl Files for Desk {
    async fn part(&self, path: &str, start: u64, length: u32) -> Result<Vec<u8>, String> {
        let length = length.min(u32::try_from(LARGEST_PART).unwrap_or(u32::MAX));
        match self.calls.call(Call::ReadPart { path: path.to_owned(), start, length }).await? {
            Outcome::Content(content) => Ok(content),
            _ => Err("The editor did not return the file".into()),
        }
    }

    async fn names(&self, folder: &str) -> Result<Vec<String>, String> {
        match self.calls.call(Call::ListFolder { path: folder.to_owned() }).await? {
            Outcome::Names(names) => Ok(names),
            _ => Err("The editor did not return the folder".into()),
        }
    }
}

impl Desk {
    fn say(&self, text: impl Into<String>) {
        let _ = self.editor.send(FromPlugin::Say(text.into()));
    }

    fn tell(&self, messages: Vec<FromPlugin>) {
        for message in messages {
            let _ = self.editor.send(message);
        }
    }

    fn report(&self, result: Result<(), String>) {
        if let Err(reason) = result {
            self.say(reason);
        }
    }

    fn collection(&self) -> Option<Rc<Collection>> {
        self.collection.borrow().clone()
    }

    /// Brings all views to the current state.
    fn draw(&self) {
        let collection = self.collection();
        let mut views = self.views.borrow_mut();
        self.tell(views.draw(collection.as_deref()));
        if let Some(own) = collection {
            self.tell(views.draw_details(&own));
        }
    }

    /// Runs a command, and shows the reason if it fails. If the user cancels a question, the command
    /// ends without a message.
    async fn execute(&self, command: String, place: Option<Place>) {
        let result = match &*command {
            "endnote" => self.open(LIST).await,
            "endnote-check" => self.open(PROBLEMS).await,
            "endnote-library" => self.change_library().await,
            "endnote-refresh" => self.refresh().await,
            "endnote-filter" => self.filter().await,
            "endnote-sort" => {
                self.sort();
                Ok(())
            }
            "endnote-show" => self.show(place),
            "endnote-open" => self.open_pdf(place).await,
            _ => Ok(()),
        };
        self.report(result);
    }

    /// Runs `endnote-cite`, which is the only command in a document.
    async fn execute_at(&self, place: DocumentPlace, project: Option<Project>) {
        let result = self.cite(place, project).await;
        self.report(result);
    }

    /// Opens a view at once, and fills it as soon as the library is there.
    async fn open(&self, view: ViewId) -> Result<(), String> {
        // The prompt for a library comes before an empty list.
        if !self.has_library().await? {
            return Ok(());
        }
        {
            let mut views = self.views.borrow_mut();
            match view {
                LIST => drop(views.list.get_or_insert_with(List::default)),
                _ => drop(views.problems.get_or_insert_default()),
            }
        }
        self.draw();
        self.tell(vec![FromPlugin::Show { view }]);
        self.fill().await
    }

    /// Reads the library for the open views. If this fails, they close.
    async fn fill(&self) -> Result<(), String> {
        let result = self.library().await;
        if !matches!(result, Ok(Some(_))) && self.collection().is_none() {
            let mut views = self.views.borrow_mut();
            for view in [LIST, PROBLEMS] {
                self.tell(vec![FromPlugin::Close { view }]);
                views.close(view);
            }
        }
        self.draw();
        result.map(drop)
    }

    async fn change_library(&self) -> Result<(), String> {
        if self.select_library().await? {
            if self.views.borrow().is_open() {
                self.draw();
                return self.fill().await;
            }
            return self.open(LIST).await;
        }
        Ok(())
    }

    async fn refresh(&self) -> Result<(), String> {
        self.is_new.set(true);
        self.fill().await?;
        if let Some(own) = self.collection() {
            self.say(format!("{} references", own.library.references.len()));
        }
        Ok(())
    }

    fn sort(&self) {
        if let Some(list) = &mut self.views.borrow_mut().list {
            list.order = list.order.next();
        }
        self.draw_list();
    }

    fn draw_list(&self) {
        self.tell(self.views.borrow_mut().draw_list(self.collection().as_deref()));
    }

    fn set_filter(&self, text: &str) {
        if let Some(list) = &mut self.views.borrow_mut().list {
            text.clone_into(&mut list.filter);
        }
        self.draw_list();
    }

    /// Filters the list while the user types. Without an answer, all references are visible again.
    async fn filter(&self) -> Result<(), String> {
        let find = async |text: String| {
            self.set_filter(&text);
            let own = self.collection();
            let count = own.map_or(0, |own| own.find(&text, Order::Author).len());
            let detail = format!("{count} reference{}", if count == 1 { "" } else { "s" });
            Ok(vec![Choice { name: text, detail, help: String::new() }])
        };
        let label = "Filter by author, year, title or journal: ".to_owned();
        let filter = self.questions.search(label, find).await;
        self.set_filter(&filter.unwrap_or_default());
        Ok(())
    }

    /// Returns the library and the index of the reference at the cursor.
    fn at(&self, place: Option<Place>) -> Result<(Rc<Collection>, usize), String> {
        let item = place.and_then(|place| place.item).and_then(|item| usize::try_from(item).ok());
        let own = self.collection();
        let own = own.zip(item).filter(|(own, item)| *item < own.library.references.len());
        own.ok_or_else(|| NO_REFERENCE.into())
    }

    fn show(&self, place: Option<Place>) -> Result<(), String> {
        let (own, index) = self.at(place)?;
        self.tell(self.views.borrow_mut().show_details(&own, index));
        Ok(())
    }

    /// Opens an attached PDF in the browser.
    async fn open_pdf(&self, place: Option<Place>) -> Result<(), String> {
        let (own, index) = self.at(place)?;
        let is_pdf = |names: &&Vec<String>| {
            names.last().is_some_and(|name| name.to_lowercase().ends_with(".pdf"))
        };
        let mut files: Vec<_> = own.library.references[index].files.iter().filter(is_pdf).collect();
        files.sort_unstable();
        files.dedup();
        if files.is_empty() {
            return Err(format!("{} does not have a PDF", own.keys[index]));
        }
        let folder = own.library.attachments.as_ref();
        let folder = folder.ok_or("The folder with the attached files is not beside this file")?;
        let paths: Vec<String> = files.iter().map(|names| names.join("/")).collect();
        let chosen = if let [_] = &*paths {
            0
        } else {
            let choices =
                paths.iter().map(|path| Choice { name: path.clone(), ..Choice::default() });
            let form = Form::Choice { choices: choices.collect() };
            let answer = self.questions.ask("Open PDF: ".into(), form).await;
            let Some(Answer::Text(name)) = answer else { return Ok(()) };
            paths.iter().position(|path| *path == name).unwrap_or(0)
        };
        let file = files[chosen].iter().fold(folder.clone(), |path, name| path::join(&path, name));
        let name = path::name(&file);
        let mut content = Vec::new();
        loop {
            let part = self.part(&file, content.len() as u64, u32::MAX).await?;
            if part.is_empty() {
                break;
            }
            content.extend(part);
            if content.len() > LARGEST_PAGE {
                return Err(format!("{name} is larger than 16 MB. Its path is {file}"));
            }
        }
        if !content.starts_with(b"%PDF-") {
            return Err(format!("{name} is not a PDF"));
        }
        self.tell(vec![FromPlugin::OpenPage { format: PageFormat::Pdf, content }]);
        Ok(())
    }
}
