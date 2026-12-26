//! The connection between the editor and the desks of the open files.

use std::collections::BTreeMap;
use std::future::pending;
use std::pin::Pin;
use std::rc::Rc;

use futures_util::StreamExt as _;
use futures_util::stream::FuturesUnordered;
use text_editor_interface::text::{cut, plain_name};
use text_editor_interface::{
    Answer, Block, BlockId, BlockMirror, Button, ButtonIcon, ButtonMirror, Calls, Document,
    DocumentEvent, DocumentId, DocumentPlace, Form, FromPlugin, Place, Program, Project,
    QuestionId, ToPlugin, edited, path,
};
use tokio::select;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::time::{Instant, sleep_until};

use crate::album::Album;
use crate::cells::{CellId, Format};
use crate::comparison::HEAD;
use crate::desk::{Arrival, CellResult, Desk, NOT_FOLDED, Source, Start, limit};
use crate::job::{Ended, Job, run as run_job};
use crate::kernel::{Kernel, PACKAGE, Picture, Told, own};
use crate::layout::lay_out;
use crate::offer;
use crate::panes::Panes;
use crate::render::{Rendered, read_page, render};
use crate::sheets::{MORE, Sheet, item_of};

/// The prompt of the console.
const CONSOLE: QuestionId = QuestionId(1);
/// The prompt for the other values of a parameter.
const VALUES: QuestionId = QuestionId(2);
/// The question whether to install the package of the kernel.
const INSTALL: QuestionId = QuestionId(3);

/// Maximum height of a picture in lines.
const TALLEST: usize = 20;
/// Maximum width of a value in a question.
const LONGEST: usize = 40;
/// Maximum number of bytes of the results of all open files. The memory of the plugin is four times as
/// large, and the kernels need it too for the outputs of the running cells.
const MOST: usize = 256 * 1024 * 1024;

/// The work of a program, which ends after the program.
type Work = Pin<Box<dyn Future<Output = ()>>>;

/// Runs the plugin until the editor closes the connection.
pub async fn run(mut messages: UnboundedReceiver<ToPlugin>, editor: UnboundedSender<FromPlugin>) {
    let (told, mut news) = unbounded_channel();
    let (finished, mut jobs) = unbounded_channel();
    let (works, mut new) = unbounded_channel();
    let mut running = FuturesUnordered::<Work>::new();
    let calls = Rc::new(Calls::new(editor.clone()));
    let mut studio = Studio {
        pages: BTreeMap::new(),
        current: None,
        panes: Panes::default(),
        console: None,
        parameter: None,
        offer: None,
        unfinished: None,
        question: None,
        widths: [80; 2],
        album: Album::new(editor.clone()),
        programs: Programs { calls: Rc::clone(&calls), told, finished, new: works },
        editor,
    };
    loop {
        let limit = studio.pages.values().filter_map(|page| page.desk.limit()).min();
        select! {
            message = messages.recv() => {
                let Some(message) = message else { return };
                if let Some(message) = calls.receive(message) {
                    studio.receive(message);
                }
            }
            Some((document, kernel, told)) = news.recv() => studio.hear(document, kernel, told),
            Some((document, finished)) = jobs.recv() => studio.finish(document, finished),
            Some(work) = new.recv() => running.push(work),
            () = async {
                if running.next().await.is_none() {
                    pending::<()>().await;
                }
            } => {}
            () = async {
                match limit {
                    Some(limit) => sleep_until(limit).await,
                    None => pending().await,
                }
            } => studio.pages.values_mut().for_each(|page| page.desk.check_limit(Instant::now())),
        }
        studio.show();
    }
}

/// Starts the programs of the desks.
#[derive(Clone)]
struct Programs {
    calls: Rc<Calls>,
    told: UnboundedSender<(DocumentId, u64, Told)>,
    finished: UnboundedSender<(DocumentId, Finished)>,
    new: UnboundedSender<Work>,
}

/// The end of a program for a file.
enum Finished {
    /// The render with this number.
    Render(u64, Rendered),
    /// The search for the command that installs the package of the kernel.
    Offer(Option<Program>),
    Install(Ended),
}

impl Programs {
    /// Returns the function that starts the kernels of a file.
    fn kernels(&self, document: DocumentId) -> Start {
        let Self { calls, told, new, .. } = self.clone();
        Box::new(move |number, folder| {
            let told = told.clone();
            let tell = move |event| {
                let _ = told.send((document, number, event));
            };
            let (kernel, work) = Kernel::start(Rc::clone(&calls), own(folder), tell);
            let _ = new.send(Box::pin(work));
            Box::new(kernel)
        })
    }

    /// Starts the render of a document with this number.
    fn render(&self, document: DocumentId, number: u64, path: &str) -> Job {
        let (job, stopped) = Job::new();
        let path = path.to_owned();
        self.start(document, async move |calls| {
            Finished::Render(number, render(calls, &path, stopped).await)
        });
        job
    }

    /// Finds the command that installs the package of the kernel.
    fn find_offer(&self, document: DocumentId, path: &str, project: Project) {
        let path = path.to_owned();
        self.start(document, async move |calls| {
            Finished::Offer(offer::find(calls, &path, &project).await)
        });
    }

    fn install(&self, document: DocumentId, program: Program) -> Job {
        let (job, stopped) = Job::new();
        self.start(document, async move |calls| {
            Finished::Install(run_job(calls, program, Vec::new(), stopped).await)
        });
        job
    }

    fn start(&self, document: DocumentId, work: impl AsyncFnOnce(&Calls) -> Finished + 'static) {
        let (calls, finished) = (Rc::clone(&self.calls), self.finished.clone());
        let _ = self.new.send(Box::pin(async move {
            let _ = finished.send((document, work(&calls).await));
        }));
    }

    /// Opens a rendered page in the browser.
    fn browse(&self, folder: &str, page: &str, editor: UnboundedSender<FromPlugin>) {
        let (calls, folder, page) = (Rc::clone(&self.calls), folder.to_owned(), page.to_owned());
        let _ = self.new.send(Box::pin(async move {
            let _ = editor.send(match read_page(&calls, &folder, &page).await {
                Ok((format, content)) => FromPlugin::OpenPage { format, content },
                Err(reason) => FromPlugin::Say(reason),
            });
        }));
    }
}

struct Studio {
    pages: BTreeMap<DocumentId, Page>,
    /// The last file that the window has shown.
    current: Option<DocumentId>,
    panes: Panes,
    /// The file of the prompt of the console.
    console: Option<DocumentId>,
    /// The place of the parameter in the prompt for its other values.
    parameter: Option<(DocumentPlace, String)>,
    /// The command in the question whether to install the package of the kernel.
    offer: Option<(DocumentId, Program)>,
    /// The reason to ask before the window closes, as the editor has it.
    unfinished: Option<String>,
    /// The next question, which opens after the views, because an open prompt keeps the pane.
    question: Option<FromPlugin>,
    /// The widths of a result below its cell and of a pane, in cells.
    widths: [usize; 2],
    album: Album,
    programs: Programs,
    editor: UnboundedSender<FromPlugin>,
}

/// An open file, and what the editor shows of its results.
struct Page {
    format: Format,
    desk: Desk,
    /// The project at the last command in the file.
    project: Option<Project>,
    /// Whether the file on the disk has the same text.
    is_saved: bool,
    /// The number of changes since the editor sent the whole text.
    changes: u32,
    blocks: BlockMirror,
    buttons: ButtonMirror,
    /// The texts in the mode line.
    status: [String; 2],
    /// The cell whose result the editor must scroll to.
    revealed: Option<CellId>,
    has_changed: bool,
}

/// The place where the user runs a command.
#[derive(Clone, Copy)]
struct Here {
    document: DocumentId,
    cell: Option<CellId>,
    /// The position in a file.
    position: u32,
    /// The view with the cursor and the item of its line, or `None` in a file.
    view: Option<(Sheet, Option<u64>)>,
}

impl Studio {
    fn tell(&self, message: FromPlugin) {
        let _ = self.editor.send(message);
    }

    fn receive(&mut self, message: ToPlugin) {
        match message {
            // The window is a new one, and it opens its files next.
            ToPlugin::Attached { width, .. } => {
                self.pages.clear();
                (self.current, self.console, self.parameter) = (None, None, None);
                self.offer = None;
                self.panes = Panes::default();
                self.album = Album::new(self.editor.clone());
                self.resize([None, Some(width)]);
            }
            ToPlugin::Resized { width } => self.resize([None, Some(width)]),
            ToPlugin::Document(event) => self.follow(event),
            ToPlugin::RunAt { command, place: DocumentPlace { document, position }, project } => {
                let Some(page) = self.pages.get_mut(&document) else { return };
                if let Some(project) = project {
                    page.desk.set_environment(project.environment.clone());
                    page.project = Some(project);
                }
                let cell = page.desk.at(position);
                self.execute(&command, Here { document, cell, position, view: None });
            }
            ToPlugin::Run { command, place: Some(Place { view, item, .. }) } => {
                let Some((sheet, document)) = self.panes.find(view) else { return };
                let cell = item.filter(|_| sheet == Sheet::Results);
                let cell = cell.and_then(|id| id.try_into().ok()).map(CellId);
                let view = Some((sheet, item));
                self.execute(&command, Here { document, cell, position: 0, view });
            }
            ToPlugin::Shown { view, is_read, .. } => self.panes.read(view, is_read),
            ToPlugin::Closed { view } => {
                if let Some((Sheet::Table, document)) = self.panes.remove(view)
                    && let Some(page) = self.pages.get_mut(&document)
                {
                    page.desk.close_table();
                }
            }
            ToPlugin::Answered { question: CONSOLE, answer } => {
                let Some(document) = self.console.take() else { return };
                if let Some(Answer::Text(code)) = answer {
                    self.evaluate(document, code);
                }
            }
            ToPlugin::Answered { question: VALUES, answer } => {
                let Some((place, name)) = self.parameter.take() else { return };
                if let Some(Answer::Text(values)) = answer
                    && let Err(reason) = self.compare(place, &name, &values)
                {
                    self.tell(FromPlugin::Say(reason));
                }
            }
            ToPlugin::Answered { question: INSTALL, answer } => {
                let Some((document, program)) = self.offer.take() else { return };
                if answer == Some(Answer::Confirmed(true))
                    && let Some(page) = self.pages.get_mut(&document)
                {
                    page.desk.install(self.programs.install(document, program));
                    page.has_changed = true;
                }
            }
            _ => {}
        }
    }

    /// Changes the widths, and lays out the results again if one differs.
    fn resize(&mut self, new: [Option<u16>; 2]) {
        let old = self.widths;
        for (own, new) in self.widths.iter_mut().zip(new) {
            *own = new.map_or(*own, usize::from);
        }
        if self.widths != old {
            self.pages.values_mut().for_each(|page| page.has_changed = true);
        }
    }

    fn follow(&mut self, event: DocumentEvent) {
        match event {
            DocumentEvent::Opened(document) => self.open(document),
            DocumentEvent::Changed { document, edits } => {
                let Some(page) = self.pages.get_mut(&document) else { return };
                page.desk.set_text(edited(page.desk.text(), &edits));
                page.changes += 1;
                page.has_changed = true;
            }
            DocumentEvent::Closed { document } => drop(self.pages.remove(&document)),
            DocumentEvent::Shown { document: Some(document), width } => {
                self.current = Some(document);
                self.resize([Some(width), None]);
            }
            DocumentEvent::Shown { .. } => {}
            DocumentEvent::Saved { document, is_saved } => {
                if let Some(page) = self.pages.get_mut(&document) {
                    page.is_saved = is_saved;
                }
            }
        }
    }

    /// Opens a file. The editor can send the whole text of an open file again, for example after a
    /// change on the disk or another name. Its kernel and its results stay then.
    fn open(&mut self, document: Document) {
        let Document { id, path, text, is_saved } = document;
        let known = self.pages.remove(&id);
        let Some(format) = Format::of(&path) else { return };
        let known = known.filter(|page| page.format == format);
        let (desk, project) = if let Some(Page { mut desk, project, .. }) = known {
            desk.set_path(path);
            desk.set_text(text);
            (desk, project)
        } else {
            let kernels = self.programs.kernels(id);
            (Desk::new(format, path, text, kernels, self.editor.clone()), None)
        };
        self.pages.insert(
            id,
            Page {
                format,
                desk,
                project,
                is_saved,
                changes: 0,
                blocks: BlockMirror::default(),
                buttons: ButtonMirror::default(),
                status: <[String; 2]>::default(),
                revealed: None,
                has_changed: true,
            },
        );
    }

    fn hear(&mut self, document: DocumentId, kernel: u64, told: Told) {
        let Some(page) = self.pages.get_mut(&document) else { return };
        let arrival = page.desk.hear(kernel, told);
        page.has_changed = true;
        self.arrive(document, arrival);
        if limit(self.pages.values_mut().map(|page| &mut page.desk), MOST) {
            self.pages.values_mut().for_each(|page| page.has_changed = true);
        }
    }

    fn finish(&mut self, document: DocumentId, finished: Finished) {
        let Some(page) = self.pages.get_mut(&document) else { return };
        let arrival = match finished {
            Finished::Render(number, rendered) => page.desk.finish_render(number, rendered),
            Finished::Install(ended) => page.desk.finish_install(ended),
            Finished::Offer(program) => {
                self.ask_to_install(document, program);
                return;
            }
        };
        page.has_changed = true;
        self.arrive(document, arrival);
    }

    /// Shows what has arrived for a file.
    fn arrive(&mut self, document: DocumentId, arrival: Option<Arrival>) {
        match arrival {
            Some(Arrival::Table) => self.panes.want(Sheet::Table, document, true),
            Some(Arrival::Log) => self.panes.want(Sheet::Render, document, false),
            Some(Arrival::InstallLog) => self.panes.want(Sheet::Install, document, false),
            Some(Arrival::NoKernel) => {
                let is_installing = self.pages.values().any(|page| page.desk.is_installing());
                if is_installing || self.offer.is_some() {
                    self.tell(FromPlugin::Say(format!("{PACKAGE} is not installed yet")));
                } else if let Some(page) = self.pages.get(&document)
                    && let Some(project) = page.project.clone()
                {
                    self.programs.find_offer(document, page.desk.path(), project);
                }
            }
            None => {}
        }
    }

    /// Shows the command that installs the package of the kernel, before it runs.
    fn ask_to_install(&mut self, document: DocumentId, program: Option<Program>) {
        let Some(project) = self.pages.get(&document).and_then(|page| page.project.as_ref()) else {
            return;
        };
        let Some(program) = program else {
            self.tell(FromPlugin::Say(format!(
                "Python does not have the package {PACKAGE}. Create a virtual environment in the \
                 project, and run the cell again"
            )));
            return;
        };
        let label = plain_name(&offer::question(&program, project));
        self.offer = Some((document, program));
        let form = Form::Confirmation;
        self.question = Some(FromPlugin::Ask { question: INSTALL, label, form });
    }

    /// Runs a command, or explains why it cannot run.
    fn execute(&mut self, command: &str, here: Here) {
        if let Err(reason) = self.try_execute(command, here) {
            self.tell(FromPlugin::Say(reason));
        }
    }

    fn try_execute(&mut self, command: &str, here: Here) -> Result<(), String> {
        let Here { document, cell, position, view } = here;
        let Some(page) = self.pages.get_mut(&document) else { return Ok(()) };
        page.has_changed = true;
        match command {
            "studio-run" => {
                let cell = cell.ok_or("The cursor is not in a cell")?;
                page.desk.run(cell);
                page.revealed = Some(cell);
                self.show_results(document, view.is_none());
            }
            "studio-run-outdated" => {
                page.desk.run_outdated()?;
                self.show_results(document, view.is_none());
            }
            "studio-interrupt" => page.desk.stop()?,
            "studio-restart" => {
                page.desk.restart()?;
                self.tell(FromPlugin::Say("The next cell starts a new kernel".into()));
            }
            "studio-compare" => {
                let (name, value) = page.desk.parameter(position)?;
                let value = cut(&plain_name(&value), LONGEST);
                let label = format!("Other values for {name} (now {value}): ");
                self.parameter = Some((DocumentPlace { document, position }, name));
                let form = Form::Text { initial: String::new() };
                self.question = Some(FromPlugin::Ask { question: VALUES, label, form });
            }
            "studio-fold" => page.desk.fold(cell.ok_or(NOT_FOLDED)?)?,
            "studio-browse" => {
                let source = match (view, cell) {
                    (Some((Sheet::Console, Some(number))), _) => Some(Source::Console(number)),
                    (Some((Sheet::Comparison, Some(cell))), _) => {
                        cell.try_into().ok().map(|cell| Source::Compared(CellId(cell)))
                    }
                    (_, cell) => cell.map(Source::Cell),
                };
                if source.is_some_and(|source| page.desk.browse(source)) {
                    return Ok(());
                }
                let (folder, rendered) = page
                    .desk
                    .page()
                    .ok_or("This result does not contain a page for the browser")?;
                self.programs.browse(folder, rendered, self.editor.clone());
            }
            "studio-render" => {
                let name = path::name(page.desk.path());
                if page.format != Format::Quarto {
                    return Err("Quarto renders only .qmd files here".into());
                }
                if !page.is_saved {
                    return Err(format!("Save {name} first"));
                }
                let programs = &self.programs;
                page.desk.render(|number, path| programs.render(document, number, path))?;
            }
            "studio-variables" => self.panes.want(Sheet::Variables, document, true),
            // The cursor is in the pane, so another view there takes its place.
            "studio-console" => self.open_console(document, view.is_some()),
            "studio-open" => {
                let Some((sheet, item)) = view else { return Ok(()) };
                self.open_item(document, sheet, item)?;
            }
            _ => {}
        }
        Ok(())
    }

    /// Shows the results of a script. The ones of a document are below its cells.
    fn show_results(&mut self, document: DocumentId, is_in_file: bool) {
        let is_script = |page: &Page| page.format == Format::Script;
        if is_in_file && self.pages.get(&document).is_some_and(is_script) {
            self.panes.want(Sheet::Results, document, false);
        }
    }

    /// Opens the cell of a result, the rows of a variable, the next rows of a table or the prompt of the
    /// console, whichever is in this line of a view.
    fn open_item(
        &mut self,
        document: DocumentId,
        sheet: Sheet,
        item: Option<u64>,
    ) -> Result<(), String> {
        let Some(page) = self.pages.get_mut(&document) else { return Ok(()) };
        match (sheet, item) {
            (Sheet::Console, _) => self.open_console(document, true),
            (Sheet::Results | Sheet::Comparison, Some(cell)) if cell != HEAD => {
                let cell = cell.try_into().ok().map(CellId);
                if let Some(position) = cell.and_then(|cell| page.desk.start_of(cell)) {
                    let changes = page.changes;
                    self.tell(FromPlugin::GoIn { document, changes, position });
                }
            }
            (Sheet::Variables, Some(item)) => {
                let mut variables = page.desk.variables().iter();
                let Some(variable) = variables.find(|own| item_of(&own.name) == item) else {
                    return Ok(());
                };
                let name = variable.name.clone();
                if !variable.is_table {
                    return Err(format!("{name} is not a table"));
                }
                page.desk.load(name, 0)?;
            }
            (Sheet::Table, Some(MORE)) => {
                if let Some(loaded) = page.desk.table() {
                    let (name, first) = (loaded.name.clone(), loaded.next());
                    page.desk.load(name, first)?;
                }
            }
            _ => return Err("This line does not belong to a cell or to a variable".into()),
        }
        Ok(())
    }

    /// Opens the console with its prompt.
    fn open_console(&mut self, document: DocumentId, takes_focus: bool) {
        self.panes.want(Sheet::Console, document, takes_focus);
        self.ask_for_code(document);
    }

    fn ask_for_code(&mut self, document: DocumentId) {
        let Some(page) = self.pages.get(&document) else { return };
        let earlier = page.desk.entries().map(|entry| entry.code.to_owned()).collect();
        self.console = Some(document);
        let (question, label) = (CONSOLE, "Python: ".into());
        self.question = Some(FromPlugin::Ask { question, label, form: Form::Recall { earlier } });
    }

    /// Runs an input of the console, and opens its prompt again.
    fn evaluate(&mut self, document: DocumentId, code: String) {
        let Some(page) = self.pages.get_mut(&document) else { return };
        if !code.trim().is_empty() {
            page.desk.evaluate(code);
            page.has_changed = true;
        }
        self.ask_for_code(document);
    }

    /// Compares the results for other values of the parameter `name` in a line.
    fn compare(
        &mut self,
        DocumentPlace { document, position }: DocumentPlace,
        name: &str,
        values: &str,
    ) -> Result<(), String> {
        let Some(page) = self.pages.get_mut(&document) else { return Ok(()) };
        // The file can have changed on the disk since the question.
        if page.desk.parameter(position).is_ok_and(|(own, _)| own != name) {
            return Err(format!("The line does not set {name} any more"));
        }
        page.desk.compare(position, values)?;
        page.has_changed = true;
        self.panes.want(Sheet::Comparison, document, false);
        Ok(())
    }

    /// Sends everything that has changed.
    fn show(&mut self) {
        let Self { pages, panes, unfinished, question, album, editor, .. } = self;
        let [width, room] = &self.widths;
        if let Some(current) = self.current
            && let Some(page) = pages.get(&current)
        {
            panes.turn(current, |sheet| sheet.has(page.format, &page.desk));
        }
        let gone = panes.close(|document| pages.contains_key(&document));
        for (id, page) in &mut *pages {
            // The kernel then also reads the open table again after each run.
            let is_watched = [Sheet::Variables, Sheet::Table].map(|sheet| panes.has(sheet, *id));
            page.desk.watch(is_watched.contains(&true));
        }
        let mut messages = gone;
        let reason = pages.values().find_map(|page| page.desk.unfinished());
        if *unfinished != reason {
            unfinished.clone_from(&reason);
            messages.push(FromPlugin::Unfinished(reason));
        }
        let has_changed = |id| pages.get(&id).is_some_and(|page| page.has_changed);
        let outdated = panes.outdated(has_changed);
        let is_new = !outdated.is_empty() || pages.values().any(|page| page.has_changed);
        for (id, page) in pages.iter_mut().filter(|(_, page)| page.has_changed) {
            page.show(*id, *width, album, editor);
        }
        for (sheet, document) in outdated {
            let Some(page) = pages.get_mut(&document) else { continue };
            let latest = sheet.latest(&page.desk);
            let area = |own: &Picture, most, is_old| album.place(own, [most, TALLEST], is_old);
            let lines = sheet.lines(&mut page.desk, *room, area);
            messages.extend(panes.update(sheet, lines, latest));
        }
        messages.extend(panes.show().into_iter().chain(question.take()));
        for message in messages {
            let _ = editor.send(message);
        }
        if is_new {
            let used = pages.values().flat_map(|page| page.desk.pictures()).collect();
            album.keep(&used);
        }
    }
}

impl Page {
    fn show(
        &mut self,
        document: DocumentId,
        width: usize,
        album: &mut Album,
        editor: &UnboundedSender<FromPlugin>,
    ) {
        self.has_changed = false;
        let state = if self.desk.runs() { "run" } else { "" };
        let results = self.desk.results();
        let outdated = results.iter().filter(|result| result.is_old && !result.runs).count();
        let note = if outdated > 0 { format!("{outdated} outdated") } else { String::new() };
        let revealed = self.revealed.take();
        if self.format == Format::Quarto {
            let blocks = results.iter().map(|result| block(result, width, album)).collect();
            if let Some(message) = self.blocks.update(document, self.changes, blocks) {
                let _ = editor.send(message);
            }
            let busy = self.desk.busy();
            let buttons = busy.into_iter().map(|(start, runs)| button(start, runs)).collect();
            if let Some(message) = self.buttons.update(document, self.changes, buttons) {
                let _ = editor.send(message);
            }
            if let Some(cell) = revealed {
                let _ = editor.send(FromPlugin::Reveal { document, block: id(cell) });
            }
        }
        let status = [state.to_owned(), note];
        if self.status != status {
            self.status.clone_from(&status);
            let [state, note] = status;
            let _ = editor.send(FromPlugin::DocumentStatus { document, state, note });
        }
    }
}

fn id(cell: CellId) -> BlockId {
    BlockId(cell.0.into())
}

/// Returns the button of a cell that runs or waits, instead of the one that runs it. A waiting cell only says
/// so, because the command would also stop the running cell.
fn button(position: u32, runs: bool) -> Button {
    let (command, label, icon) = if runs {
        (Some("studio-interrupt".into()), "Stop", Some(ButtonIcon::Stop))
    } else {
        (None, "Waiting", None)
    };
    Button { position, command, label: label.into(), icon }
}

/// Lays out a result, and sends its new pictures.
fn block(result: &CellResult<'_>, width: usize, album: &mut Album) -> Block {
    let CellResult { cell, position, is_old, is_folded, contents, .. } = *result;
    let area = |picture: &Picture| album.place(picture, [width, TALLEST], false);
    let lines = Some(lay_out(&contents.parts, area));
    Block { id: id(cell), position, lines, is_old, is_folded }
}
