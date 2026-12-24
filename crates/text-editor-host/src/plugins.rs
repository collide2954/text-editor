use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::Sender;

use text_editor_protocol::{Answer, Call, Event, FileId, Problem};
use text_editor_text::{Change, Text};

use crate::allowed::Allowed;
use crate::later::Later;
use crate::painter::{self, Job};
use crate::plugin::{Plugin, bundled};
use crate::server::{self, Question, Server};

type Tell = Arc<dyn Fn(Event) + Send + Sync>;

struct File {
    plugin: usize,
    path: PathBuf,
    text: Text,
    root: PathBuf,
}

/// The plugins of one window. Each starts with the first file that it takes.
pub struct Plugins {
    all: Vec<Plugin>,
    tell: Tell,
    allowed: Allowed,
    painters: BTreeMap<usize, Sender<Job>>,
    servers: BTreeMap<(usize, PathBuf), Server>,
    files: BTreeMap<FileId, File>,
}

impl Plugins {
    pub fn new(data: &Path, tell: impl Fn(Event) + Send + Sync + 'static) -> Self {
        let all = bundled().into_iter().filter_map(|plugin| {
            plugin.map_err(|error| tell(Event::Notice(format!("A plugin is broken: {error}")))).ok()
        });
        Self {
            all: all.collect(),
            tell: Arc::new(tell),
            allowed: Allowed::new(data),
            painters: BTreeMap::new(),
            servers: BTreeMap::new(),
            files: BTreeMap::new(),
        }
    }

    /// Lets a plugin run its program from now on.
    pub fn allow(&mut self, name: &str) -> Result<Answer, Problem> {
        let found = self.all.iter().position(|plugin| plugin.name == name);
        let server = found.and_then(|index| Some((index, self.all[index].server.clone()?)));
        let Some((index, server)) = server else { return Err(Problem::UnknownPlugin) };
        let added = self.allowed.add(name, &server.program);
        added.map_err(|error| Problem::System(error.to_string()))?;
        let files = self.files.iter().filter(|(_, file)| file.plugin == index);
        let files: Vec<_> = files.map(|(id, _)| *id).collect();
        for id in files {
            self.serve(id);
        }
        Ok(Answer::Done)
    }

    /// Hands a call that worked to the plugin of its file.
    pub fn follow(&mut self, call: Call, answer: Answer) {
        match (call, answer) {
            (_, Answer::Opened { file, path, text }) => self.open(file, path.into(), &text),
            (Call::Edit { file, change }, _) => self.edit(file, change),
            (Call::Save { file, .. }, _) => self.tell_server(file, server::Job::Save(file)),
            (Call::Close { file }, _) => {
                self.paint(file, Job::Close(file));
                self.tell_server(file, server::Job::Close(file));
                self.files.remove(&file);
            }
            _ => {}
        }
    }

    /// Answers a question about a file later.
    pub fn ask(&self, file: FileId, question: Question, later: Later) {
        self.tell_server(file, server::Job::Ask(file, question, later));
    }

    fn open(&mut self, id: FileId, path: PathBuf, text: &str) {
        let Some(index) = self.all.iter().position(|plugin| plugin.takes(&path)) else { return };
        let plugin = self.all[index].clone();
        let text = Text::from(text);
        if let Some(grammar) = plugin.grammar {
            let tell = Arc::clone(&self.tell);
            let start = || painter::start(grammar, move |event| tell(event));
            let painter = self.painters.entry(index).or_insert_with(start);
            let _ = painter.send(Job::Open(id, text.clone()));
        }
        let roots = plugin.server.as_ref().map_or(&[][..], |server| &server.roots);
        let root = root(&path, roots);
        self.files.insert(id, File { plugin: index, path, text, root });
        let Some(server) = plugin.server else { return };
        if self.allowed.has(&plugin.name, &server.program) {
            self.serve(id);
        } else {
            (self.tell)(Event::Asks { plugin: plugin.name, program: server.program });
        }
    }

    fn edit(&mut self, id: FileId, change: Change) {
        if let Some(file) = self.files.get_mut(&id) {
            let _ = change.apply(&mut file.text);
        }
        self.tell_server(id, server::Job::Edit(id, change.clone()));
        self.paint(id, Job::Edit(id, change));
    }

    fn serve(&mut self, id: FileId) {
        let Some(file) = self.files.get(&id) else { return };
        let Some(server) = self.all[file.plugin].server.clone() else { return };
        let tell = Arc::clone(&self.tell);
        let (key, root) = ((file.plugin, file.root.clone()), file.root.clone());
        let start =
            || Server::start(server.program, server.language, root, move |event| tell(event));
        let running = self.servers.entry(key).or_insert_with(start);
        running.send(server::Job::Open(id, file.path.clone(), file.text.clone()));
    }

    fn paint(&self, id: FileId, job: Job) {
        let painter = self.files.get(&id).and_then(|file| self.painters.get(&file.plugin));
        if let Some(painter) = painter {
            let _ = painter.send(job);
        }
    }

    fn tell_server(&self, id: FileId, job: server::Job) {
        let Some(file) = self.files.get(&id) else { return };
        if let Some(server) = self.servers.get(&(file.plugin, file.root.clone())) {
            server.send(job);
        }
    }
}

/// The nearest folder around a file with one of these names in it. The first name counts most.
fn root(path: &Path, names: &[String]) -> PathBuf {
    let folder = path.parent().unwrap_or(path);
    let nearest = |name: &String| folder.ancestors().find(|folder| folder.join(name).exists());
    names.iter().find_map(nearest).unwrap_or(folder).to_owned()
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn the_root_is_the_workspace_and_not_the_crate() {
        let work = tempfile::tempdir().unwrap();
        let inner = work.path().join("crates/a/src");
        fs::create_dir_all(&inner).unwrap();
        fs::write(work.path().join("Cargo.lock"), "").unwrap();
        fs::write(work.path().join("crates/a/Cargo.toml"), "").unwrap();
        let names = ["Cargo.lock", "Cargo.toml"].map(str::to_owned);
        assert_eq!(root(&inner.join("lib.rs"), &names), work.path());
        assert_eq!(root(&inner.join("lib.rs"), &names[1..]), work.path().join("crates/a"));
        assert_eq!(root(&inner.join("lib.rs"), &[]), inner);
    }
}
