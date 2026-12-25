//! The program beside the files.

mod allowed;
mod bin;
mod compare;
mod files;
mod folders;
mod git;
mod later;
mod outlet;
mod packages;
mod painter;
mod plugin;
mod plugins;
mod server;
mod terminal;
mod terminals;
mod work;

use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::mpsc::{Sender, channel};
use std::thread;

use text_editor_protocol::{
    Answer, Call, FileId, FromHost, Problem, Reply, Request, VERSION, read, write,
};

use bin::Bin;
use compare::Comparer;
pub use files::Files;
use files::from_home;
use git::{Action, Git};
use later::Later;
use plugins::Plugins;
use server::Question;
use terminal::Size;
use terminals::Terminals;
use work::Works;

/// Answers the calls of one window until its connection ends. The folder is for the data of the
/// host.
pub fn serve(
    data: &Path,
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
            plugins: Plugins::new(data, tell()),
            terminals: Terminals::new(tell()),
            git: Git::new(
                move |reply| {
                    let _ = later.send(FromHost::Reply(reply));
                },
                tell(),
                comparer.clone(),
            ),
            comparer,
            works: Works::new(Bin::of_system()),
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
    plugins: Plugins,
    terminals: Terminals,
    git: Git,
    comparer: Comparer,
    works: Works,
    sender: Sender<FromHost>,
    greeted: bool,
}

fn list(folder: &Path) -> Result<Answer, Problem> {
    folders::read(folder).map(Answer::Folder).map_err(files::system)
}

/// The start of a text file, or what is in a folder.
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

    /// Looks at a file that was opened or saved, and at none that was closed.
    fn look_after(&self, call: &Call, answer: &Answer) {
        match (call, answer) {
            (_, Answer::Opened { file, .. }) => {
                if let Some(text) = self.files.text(*file) {
                    self.comparer.open(*file, text);
                }
                self.look(*file);
            }
            (Call::Save { file, .. }, _) => self.look(*file),
            (Call::Close { file }, _) => {
                self.git.forget(*file);
                self.comparer.close(*file);
            }
            _ => {}
        }
    }

    /// Tells how a file is on the disk, and later what Git says about it.
    fn look(&self, file: FileId) {
        if let Some(kept) = self.files.kept(file) {
            let _ = self.sender.send(FromHost::Event(kept));
        }
        if let Ok(path) = self.files.path(file) {
            self.git.look(file, path);
        }
    }

    /// Does what a call asks. Without an answer, the call needs none, or it comes later from
    /// another thread.
    fn run(&mut self, id: u64, call: &Call) -> Result<Option<Answer>, Problem> {
        let answer = match call {
            Call::Hello { version: VERSION } => {
                self.greeted = true;
                Answer::Hello { version: VERSION }
            }
            Call::Hello { .. } => return Err(Problem::Version { host: VERSION }),
            _ if !self.greeted => return Err(Problem::NoHello),
            Call::Open { path } if !from_home(path).is_dir() => self.files.open(path)?,
            Call::Open { path } | Call::List { path } => {
                let path = from_home(path);
                self.beside(id, move || list(&path));
                return Ok(None);
            }
            Call::Read { path } => {
                let path = from_home(path);
                self.beside(id, move || preview(&path));
                return Ok(None);
            }
            Call::Plan { work } => {
                let (works, work) = (self.works.clone(), work.clone());
                self.beside(id, move || works.plan(&work));
                return Ok(None);
            }
            Call::Work { steps } => {
                let (works, steps) = (self.works.clone(), steps.clone());
                self.beside(id, move || works.run(&steps));
                return Ok(None);
            }
            Call::TakeBack { work } => {
                let (works, work) = (self.works.clone(), *work);
                self.beside(id, move || works.take_back(work));
                return Ok(None);
            }
            Call::Standings { folder } => {
                self.git.standings(folder.into(), Later::new(id, self.sender.clone()));
                return Ok(None);
            }
            Call::Edit { file, change } => {
                let answer = self.files.edit(*file, change)?;
                self.plugins.follow(call.clone(), answer);
                if let Some(text) = self.files.text(*file) {
                    self.comparer.edit(*file, text);
                }
                return Ok(None);
            }
            Call::Save { file, overwrite } => self.files.save(*file, *overwrite)?,
            Call::Close { file } => self.files.close(*file)?,
            Call::Plugins { active } => self.plugins.choose(active.clone()),
            Call::Package { bytes } => self.plugins.take(bytes)?,
            Call::Allow { plugin, program } => self.plugins.allow(plugin, program)?,
            Call::Look => {
                self.files.all().for_each(|file| self.look(file));
                return Ok(None);
            }
            Call::Stage { file } => {
                self.git.start(id, self.files.path(*file)?, Action::Stage);
                return Ok(None);
            }
            Call::Commit { file, message } => {
                let action = Action::Commit { message: message.clone() };
                self.git.start(id, self.files.path(*file)?, action);
                return Ok(None);
            }
            Call::StartTerminal { file, rows, cells } => {
                let path = file.map(|file| self.files.path(file)).transpose()?;
                let size = Size { rows: *rows, cells: *cells };
                self.terminals.start(path.as_deref().and_then(Path::parent), size)?
            }
            Call::Type { terminal, bytes } => {
                self.terminals.get(*terminal)?.type_in(bytes.clone());
                return Ok(None);
            }
            Call::Program { terminal } => {
                let terminal = self.terminals.get(*terminal)?;
                terminal.name_program(Later::new(id, self.sender.clone()));
                return Ok(None);
            }
            Call::EndTerminal { terminal } => self.terminals.end(*terminal)?,
            Call::Complete { file, position } => {
                return self.ask(id, *file, Question::Complete(*position));
            }
            Call::Import { file, list, entry } => {
                return self.ask(id, *file, Question::Import { list: *list, entry: *entry });
            }
            Call::Define { file, position } => {
                return self.ask(id, *file, Question::Define(*position));
            }
            Call::Describe { file, position } => {
                return self.ask(id, *file, Question::Describe(*position));
            }
            Call::Rename { file, position, name } => {
                return self.ask(id, *file, Question::Rename(*position, name.clone()));
            }
            Call::Format { file } => return self.ask(id, *file, Question::Format),
            Call::Resize { terminal, rows, cells } => {
                self.terminals.get(*terminal)?.resize(Size { rows: *rows, cells: *cells });
                return Ok(None);
            }
        };
        Ok(Some(answer))
    }

    /// Finds an answer on a thread of its own, because a slow disk can take long.
    fn beside(&self, id: u64, find: impl FnOnce() -> Result<Answer, Problem> + Send + 'static) {
        let later = Later::new(id, self.sender.clone());
        thread::spawn(move || later.answer(find()));
    }

    /// Asks the language server of a file, which answers later.
    fn ask(&self, id: u64, file: FileId, question: Question) -> Result<Option<Answer>, Problem> {
        self.files.path(file)?;
        self.plugins.ask(file, question, Later::new(id, self.sender.clone()));
        Ok(None)
    }
}
