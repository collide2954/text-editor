//! The host process, which reads and writes files and runs Git, language servers and shells.

mod allowed;
mod background;
mod bin;
mod code;
mod compare;
mod console;
mod disk;
mod environment;
mod files;
mod folders;
mod gathering;
mod git;
mod guard;
mod later;
mod link;
mod linked;
mod outlet;
mod packages;
mod painter;
mod plugin;
mod plugins;
mod project;
mod search;
mod server;
mod shell;
mod terminal;
mod terminals;
mod trusted;
mod work;
mod writing;

use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::mpsc::{Sender, channel};
use std::thread;

use text_editor_protocol::{
    Answer, Call, FileId, FromHost, Problem, Reply, Request, TerminalId, VERSION, read, write,
};
use text_editor_text::{Change, Query, Text};

pub use background::{check_code, run as run_in_background};
use bin::Bin;
use compare::Comparer;
use console::Piece;
use disk::Watcher;
pub use files::Files;
use files::from_home;
use git::{Action, Git};
pub use guard::{Rest, run as guard};
use later::Later;
use link::ToBackground;
use linked::Linked;
use plugins::Plugins;
use server::Question;
use terminal::Size;
use terminals::Terminals;
use trusted::Trusted;
use work::Works;

/// Handles the requests of one window until its connection closes. `data` is the data folder of the
/// host, and `host` is the path of its program.
pub fn serve(
    data: &Path,
    host: &Path,
    reader: &mut impl Read,
    writer: &mut (impl Write + Send),
) -> io::Result<()> {
    let (sender, messages) = channel();
    thread::scope(|scope| {
        let writing = scope.spawn(move || {
            messages.into_iter().try_for_each(|message: FromHost| write(writer, &message))
        });
        let tell = || {
            let sender = sender.clone();
            move |event| {
                let _ = sender.send(FromHost::Event(event));
            }
        };
        let later = sender.clone();
        let comparer = Comparer::start(tell());
        let mut host = Host {
            files: Files::default(),
            watcher: Watcher::start(tell()),
            plugins: Plugins::new(data, tell()),
            terminals: Terminals::new(tell()),
            git: Git::new(
                move |reply| {
                    let _ = later.send(FromHost::Reply(reply));
                },
                tell(),
                comparer.clone(),
                Trusted::new(data),
                git::Stores { discarded: git::Discarded::new(data), bin: Bin::of_system() },
                host,
            ),
            comparer,
            works: Works::new(Bin::of_system()),
            searches: search::Last::default(),
            linked: Linked::new(data, host, tell()),
            sender: sender.clone(),
            greeted: false,
        };
        let read = host.answer(reader, |reply| {
            sender.send(FromHost::Reply(reply)).map_err(|_| io::ErrorKind::BrokenPipe.into())
        });
        drop((host, sender));
        let written = writing.join().unwrap_or_else(|_| Err(io::ErrorKind::BrokenPipe.into()));
        written.and(read)
    })
}

struct Host {
    files: Files,
    watcher: Watcher,
    plugins: Plugins,
    terminals: Terminals,
    git: Git,
    comparer: Comparer,
    works: Works,
    searches: search::Last,
    linked: Linked,
    sender: Sender<FromHost>,
    greeted: bool,
}

fn list(folder: &Path) -> Result<Answer, Problem> {
    folders::read(folder).map(Answer::Folder).map_err(files::system)
}

/// Returns the start of a text file, or the contents of a folder.
fn preview(path: &Path) -> Result<Answer, Problem> {
    if path.is_dir() { list(path) } else { files::start(path).map(Answer::Text) }
}

impl Host {
    fn answer(
        &mut self,
        reader: &mut impl Read,
        send: impl Fn(Reply) -> io::Result<()>,
    ) -> io::Result<()> {
        while let Some(Request { id, call }) = read(reader)? {
            let Some(result) = self.run(id, &call).transpose() else { continue };
            let done = result.as_ref().ok().cloned();
            send(Reply { id, result })?;
            if let Some(answer) = done {
                self.look_after(&call, &answer);
                self.plugins.follow(call, answer);
            }
        }
        Ok(())
    }

    /// Starts to watch a file that was opened, requests the Git state of a file that was opened,
    /// loaded or saved, and forgets a file that was closed.
    fn look_after(&self, call: &Call, answer: &Answer) {
        match (call, answer) {
            (_, Answer::Opened { file, .. }) => {
                if let Some(text) = self.files.text(*file) {
                    self.comparer.open(*file, text);
                }
                if let Some(disk) = self.files.disk(*file) {
                    self.watcher.open(*file, disk);
                }
                self.look(*file);
                let new = self.files.new_file(*file).filter(|_| matches!(call, Call::Open { .. }));
                if let Some(new) = new {
                    let _ = self.sender.send(FromHost::Event(new));
                }
            }
            (
                Call::Save { file, .. }
                | Call::SaveAs { file: Some(file), .. }
                | Call::Reload { file },
                _,
            ) => self.look(*file),
            (Call::Close { file }, _) => {
                self.watcher.close(*file);
                self.git.forget(*file);
                self.comparer.close(*file);
            }
            _ => {}
        }
    }

    fn look_at_all(&mut self) {
        self.watcher.look();
        self.files.all().for_each(|file| self.look(file));
        self.plugins.look();
    }

    /// Sends the line endings of a file and whether it is read-only, and requests its Git state.
    fn look(&self, file: FileId) {
        if let Some(kept) = self.files.kept(file) {
            let _ = self.sender.send(FromHost::Event(kept));
        }
        if let Ok(path) = self.files.path(file) {
            self.git.look(file, path);
        }
    }

    /// Leaves a call to the thread for the work with files or to the one for Git.
    fn queue(&mut self, id: u64, call: Call) {
        match call {
            Call::Standings { folder } => {
                self.git.standings(folder.into(), Later::new(id, self.sender.clone()));
            }
            Call::Plan { .. } | Call::Work { .. } | Call::TakeBack { .. } => self.work(id, call),
            Call::StopGit { call } => self.git.stop(call),
            _ => self.git.view(call, Later::new(id, self.sender.clone())),
        }
    }

    /// Runs a call and returns its answer. `None` means that the call does not need an answer, or
    /// that another thread sends it later.
    fn run(&mut self, id: u64, call: &Call) -> Result<Option<Answer>, Problem> {
        let answer = match call {
            Call::Hello { version: VERSION } => {
                self.greeted = true;
                Answer::Hello { version: VERSION }
            }
            Call::Hello { .. } => return Err(Problem::Version { host: VERSION }),
            _ if !self.greeted => return Err(Problem::NoHello),
            Call::NumberFrom { first } => self.number_from(*first),
            Call::Open { path } if !from_home(path).is_dir() => self.files.open(path)?,
            Call::Open { .. }
            | Call::List { .. }
            | Call::ProjectFiles { .. }
            | Call::Search { .. }
            | Call::Read { .. } => {
                self.look_up(id, call);
                return Ok(None);
            }
            Call::Reopen { file, path } => self.files.reopen(*file, path)?,
            Call::Color { path, code } => {
                let later = Later::new(id, self.sender.clone());
                self.plugins.color_code(&from_home(path), code.clone(), later);
                return Ok(None);
            }
            Call::StartPlugin { .. }
            | Call::AllowRights { .. }
            | Call::ToPlugin { .. }
            | Call::OpenForPlugin { .. }
            | Call::StopPlugin { .. }
            | Call::ProjectFor { .. } => return self.run_for_plugin(call),
            Call::Plan { .. }
            | Call::Work { .. }
            | Call::TakeBack { .. }
            | Call::Standings { .. }
            | Call::Repository { .. }
            | Call::Arrange { .. }
            | Call::Draft { .. }
            | Call::CommitDraft { .. }
            | Call::Git { .. }
            | Call::StopGit { .. } => {
                self.queue(id, call.clone());
                return Ok(None);
            }
            Call::Edit { file, change } => return self.edit(*file, change).map(|()| None),
            Call::Replace { file, text, edits } => self.replace(*file, text, *edits)?,
            Call::Reload { file } => self.files.reload(*file)?,
            Call::Save { file, overwrite } => self.files.save(*file, *overwrite)?,
            Call::SaveAs { file, path, text, overwrite } => {
                self.files.save_as(*file, path, text, *overwrite)?
            }
            Call::Close { file } => self.files.close(*file)?,
            Call::Plugins { active } => self.plugins.choose(active.clone()),
            Call::Package { bytes } => self.plugins.take(bytes)?,
            Call::Allow { plugin, programs } => self.plugins.allow(plugin, programs)?,
            Call::Trust { project } => self.plugins.trust(project)?,
            Call::Code { file, start, end } => self.plugins.code(*file, *start..*end)?,
            Call::Environments { file } => self.plugins.environments(*file)?,
            Call::UseEnvironment { file, folder } => {
                self.plugins.use_environment(*file, folder.as_deref())?
            }
            Call::Look => {
                self.look_at_all();
                return Ok(None);
            }
            Call::Stage { file } | Call::Commit { file, .. } => {
                return self.start_git(id, *file, call);
            }
            Call::StartTerminal { file, folder, rows, cells } => {
                let size = Size { rows: *rows, cells: *cells };
                self.start_terminal(*file, folder.as_deref(), size)?
            }
            Call::Type { terminal, .. }
            | Call::Resize { terminal, .. }
            | Call::Program { terminal }
            | Call::Scrollback { terminal }
            | Call::Run { terminal, .. }
            | Call::RunCode { terminal, .. }
            | Call::Locate { terminal, .. } => return self.run_in_terminal(id, *terminal, call),
            Call::EndTerminal { terminal } => self.terminals.end(*terminal)?,
            Call::Complete { file, .. }
            | Call::Import { file, .. }
            | Call::Define { file, .. }
            | Call::Describe { file, .. }
            | Call::Rename { file, .. }
            | Call::Actions { file, .. }
            | Call::Act { file, .. }
            | Call::Signature { file, .. }
            | Call::References { file, .. }
            | Call::SyntaxNodes { file, .. }
            | Call::Symbols { file }
            | Call::ProjectSymbols { file, .. }
            | Call::Test { file, .. }
            | Call::Format { file, .. } => {
                self.files.check_sync(*file)?;
                self.ask(id, *file, call.clone());
                return Ok(None);
            }
        };
        Ok(Some(answer))
    }

    /// Reads a folder or a file on another thread, which sends the answer.
    fn look_up(&self, id: u64, call: &Call) {
        match call {
            Call::Open { path } | Call::List { path } => {
                let path = from_home(path);
                self.beside(id, move || list(&path));
            }
            Call::ProjectFiles { folder, all } => {
                let (folder, names, all) = (from_home(folder), self.plugins.root_names(), *all);
                self.beside(id, move || {
                    let root = project::root(&folder, &names).map_err(files::system)?;
                    Ok(project::files(&root, all))
                });
            }
            Call::Search { folder, input, is_regex, all } => {
                let (folder, names, all) = (from_home(folder), self.plugins.root_names(), *all);
                let query = Query::new(input, *is_regex);
                let (open, turn) = (self.files.texts(), self.searches.next());
                self.beside(id, move || {
                    let query = query.map_err(Problem::System)?;
                    let root = project::root(&folder, &names).map_err(files::system)?;
                    search::search(&root, &query, all, &open, &turn)
                });
            }
            Call::Read { path } => {
                let path = from_home(path);
                self.beside(id, move || preview(&path));
            }
            _ => {}
        }
    }

    const fn number_from(&mut self, first: u32) -> Answer {
        self.files.number_from(first);
        self.terminals.number_from(first);
        self.plugins.number_from(first);
        Answer::Done
    }

    fn start_terminal(
        &mut self,
        file: Option<FileId>,
        folder: Option<&str>,
        size: Size,
    ) -> Result<Answer, Problem> {
        let path = file.map(|file| self.files.path(file)).transpose()?;
        let environment = file.and_then(|file| self.plugins.environment_for_terminal(file));
        let folder = folder.map(Path::new).or_else(|| path.as_deref().and_then(Path::parent));
        self.terminals.start(folder, environment.as_ref(), size)
    }

    fn start_git(&mut self, id: u64, file: FileId, call: &Call) -> Result<Option<Answer>, Problem> {
        let action = match call {
            Call::Commit { message, .. } => Action::Commit { message: message.clone() },
            _ => Action::Stage,
        };
        self.git.start(id, self.files.path(file)?, action);
        Ok(None)
    }

    /// Runs a call for the code of a plugin, with the same result as `run`. The background host
    /// handles most of them.
    fn run_for_plugin(&self, call: &Call) -> Result<Option<Answer>, Problem> {
        let message = match call {
            Call::StartPlugin { plugin, zone, width } => {
                let (hash, holder) = self.plugins.code_of(plugin)?;
                let (plugin, zone, width) = (plugin.clone(), zone.clone(), *width);
                self.linked.send(ToBackground::Attach { plugin, hash, holder, zone, width });
                return Ok(Some(Answer::Done));
            }
            Call::AllowRights { plugin, rights } => {
                return self.plugins.allow_rights(plugin, rights).map(Some);
            }
            Call::ProjectFor { plugin, path } => {
                return self.plugins.project_for(plugin, path).map(Some);
            }
            Call::ToPlugin { plugin, message } => {
                ToBackground::Message { plugin: plugin.clone(), body: message.clone() }
            }
            Call::OpenForPlugin { plugin, question, path, is_folder } => {
                let (plugin, path) = (plugin.clone(), path.clone());
                ToBackground::Select { plugin, question: *question, path, is_folder: *is_folder }
            }
            Call::StopPlugin { plugin } => ToBackground::Stop { plugin: plugin.clone() },
            _ => return Ok(None),
        };
        self.linked.send(message);
        Ok(None)
    }

    /// Runs a call on a terminal, with the same result as `run`.
    fn run_in_terminal(
        &self,
        id: u64,
        terminal: TerminalId,
        call: &Call,
    ) -> Result<Option<Answer>, Problem> {
        let later = || Later::new(id, self.sender.clone()).or(Problem::UnknownTerminal);
        let terminal = self.terminals.get(terminal)?;
        match call {
            Call::Type { bytes, .. } => terminal.type_in(bytes.clone()),
            Call::Resize { rows, cells, .. } => {
                terminal.resize(Size { rows: *rows, cells: *cells });
            }
            Call::Program { .. } => terminal.name_program(later()),
            Call::Scrollback { .. } => terminal.send_text(later()),
            Call::Run { folder, words, .. } => {
                terminal.run(folder.into(), words.clone(), later());
            }
            Call::RunCode { code, .. } => {
                let runner = self.plugins.runner(&code.plugin)?;
                terminal.run_code(Piece { code: code.clone(), runner });
            }
            Call::Locate { path, .. } => {
                let missing = || format!("No file {path} in the folder of the shell");
                let found = terminal.locate(path).ok_or_else(|| Problem::System(missing()))?;
                return Ok(Some(Answer::Path(found.to_string_lossy().into_owned())));
            }
            _ => {}
        }
        Ok(None)
    }

    fn edit(&mut self, file: FileId, change: &Change) -> Result<(), Problem> {
        let is_loaded = self.files.edit(file, change)?;
        self.plugins.edit(file, change.clone());
        if let Some(text) = self.files.text(file) {
            self.comparer.edit(file, text);
        }
        // The document now has a newer version of the disk, which is the same state as after a save.
        if is_loaded {
            self.plugins.saved(file);
            self.look(file);
        }
        Ok(())
    }

    fn replace(&mut self, file: FileId, text: &str, edits: u64) -> Result<Answer, Problem> {
        let answer = self.files.replace(file, text)?;
        self.comparer.replace(file, Text::from(text), edits);
        Ok(answer)
    }

    fn work(&self, id: u64, call: Call) {
        let works = self.works.clone();
        match call {
            Call::Plan { work } => self.beside(id, move || works.plan(&work)),
            Call::Work { steps } => self.beside(id, move || works.run(&steps)),
            Call::TakeBack { work } => self.beside(id, move || works.take_back(work)),
            _ => {}
        }
    }

    /// Computes an answer on a separate thread, because a slow disk can take a long time.
    fn beside(&self, id: u64, find: impl FnOnce() -> Result<Answer, Problem> + Send + 'static) {
        let later = Later::new(id, self.sender.clone());
        thread::spawn(move || later.answer(find()));
    }

    /// Forwards a call to the plugin of a file or to its language server, which answers later.
    fn ask(&self, id: u64, file: FileId, call: Call) {
        let later = Later::new(id, self.sender.clone());
        let question = match call {
            Call::Complete { position, .. } => Question::Complete(position),
            Call::Import { list, entry, .. } => Question::Import { list, entry },
            Call::Define { position, .. } => Question::Define(position),
            Call::Describe { position, .. } => Question::Describe(position),
            Call::Rename { position, name, .. } => Question::Rename(position, name),
            Call::Actions { range, .. } => Question::Actions(range),
            Call::Act { action, .. } => Question::Act(action),
            Call::Signature { position, .. } => Question::Signature(position),
            Call::References { position, .. } => Question::References(position),
            Call::SyntaxNodes { positions, .. } => Question::SyntaxNodes(positions),
            Call::Symbols { .. } => Question::Symbols,
            Call::ProjectSymbols { query, .. } => Question::ProjectSymbols(query),
            Call::Test { position, .. } => return self.plugins.test(file, position, later),
            Call::Format { imports: true, .. } => Question::Organize,
            Call::Format { .. } => Question::Format,
            _ => return,
        };
        self.plugins.ask(file, question, later);
    }
}
