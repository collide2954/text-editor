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

impl File {
    /// What its server is known by.
    fn key(&self) -> (usize, PathBuf) {
        (self.plugin, self.root.clone())
    }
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
            (Call::Save { file, .. }, _) => self.tell_servers(|| server::Job::Save(file)),
            (Call::Close { file }, _) => {
                self.paint(file, Job::Close(file));
                self.tell_servers(|| server::Job::Close(file));
                if let Some(file) = self.files.remove(&file) {
                    self.end_unused(&file.key());
                }
            }
            _ => {}
        }
    }

    /// Answers a question about a file later.
    pub fn ask(&self, file: FileId, question: Question, later: Later) {
        let Some(server) = self.files.get(&file).and_then(|file| self.servers.get(&file.key()))
        else {
            return;
        };
        server.send(server::Job::Ask(file, question, later));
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
        let root = self.home(index, &path, root(&path, roots));
        self.files.insert(id, File { plugin: index, path, text, root });
        let Some(server) = plugin.server else { return };
        if self.allowed.has(&plugin.name, &server.program) {
            self.serve(id);
        } else {
            (self.tell)(Event::Asks { plugin: plugin.name, program: server.program });
        }
    }

    /// The folder of the server for a file. Without a server for its own folder, it is one that led
    /// to the file, since a library needs no server of its own.
    fn home(&mut self, plugin: usize, path: &Path, own: PathBuf) -> PathBuf {
        if self.servers.contains_key(&(plugin, own.clone())) {
            return own;
        }
        let mut servers = self.servers.iter_mut().filter(|((index, _), _)| *index == plugin);
        let found = servers.find_map(|((_, root), server)| server.has_found(path).then_some(root));
        found.cloned().unwrap_or(own)
    }

    /// Ends the servers without files, except one. The user can come back to the last project, and
    /// a server needs long to start.
    fn end_unused(&mut self, except: &(usize, PathBuf)) {
        let files = &self.files;
        let is_used = |key: &_| files.values().any(|file| file.key() == *key);
        self.servers.retain(|key, _| key == except || is_used(key));
    }

    fn edit(&mut self, id: FileId, change: Change) {
        if let Some(file) = self.files.get_mut(&id) {
            let _ = change.apply(&mut file.text);
        }
        self.tell_servers(|| server::Job::Edit(id, change.clone()));
        self.paint(id, Job::Edit(id, change));
    }

    fn serve(&mut self, id: FileId) {
        let Some(file) = self.files.get(&id) else { return };
        let Some(server) = self.all[file.plugin].server.clone() else { return };
        let tell = Arc::clone(&self.tell);
        let (key, root) = (file.key(), file.root.clone());
        if !self.servers.contains_key(&key) {
            let new =
                Server::start(server.program, server.language, root, move |event| tell(event));
            for (id, file) in self.files.iter().filter(|(_, file)| file.key() != key) {
                new.send(server::Job::OpenElsewhere(*id, file.path.clone(), file.text.clone()));
            }
            self.servers.insert(key.clone(), new);
        }
        for (other, server) in &self.servers {
            let job = if *other == key { server::Job::Open } else { server::Job::OpenElsewhere };
            server.send(job(id, file.path.clone(), file.text.clone()));
        }
        self.end_unused(&key);
    }

    fn paint(&self, id: FileId, job: Job) {
        let painter = self.files.get(&id).and_then(|file| self.painters.get(&file.plugin));
        if let Some(painter) = painter {
            let _ = painter.send(job);
        }
    }

    /// Tells every server, since an answer of one can be about a file of another.
    fn tell_servers(&self, job: impl Fn() -> server::Job) {
        for server in self.servers.values() {
            server.send(job());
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

    #[cfg(unix)]
    use text_editor_protocol::{FromHost, Spot};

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

    /// Folders with one file each, and a server that finds each name in one of them.
    #[cfg(unix)]
    struct Projects {
        folder: tempfile::TempDir,
        plugins: Plugins,
    }

    #[cfg(unix)]
    impl Projects {
        fn new(target: &str) -> Self {
            use std::os::unix::fs::PermissionsExt;
            let folder = tempfile::tempdir().unwrap();
            for name in ["a", "b", "c"] {
                fs::create_dir(folder.path().join(name)).unwrap();
                fs::write(folder.path().join(name).join("Cargo.toml"), "").unwrap();
                fs::write(folder.path().join(name).join("lib.rs"), "ab\nab\n").unwrap();
            }
            let place = r#"{"line":1,"character":0}"#;
            let target = path(&folder, target);
            let script = format!(
                r#"#!/bin/sh
while read -r _ length; do
    read -r _
    body=$(dd bs=1 count="${{length%?}}" 2>/dev/null)
    case $body in '{{"id":'*) ;; *) continue ;; esac
    id=${{body#*:}}
    answer='{{"id":'${{id%%,*}}',"result":{{"uri":"file://{}","range":{{"start":{place},"end":{place}}}}}}}'
    printf 'Content-Length: %d\r\n\r\n%s' "${{#answer}}" "$answer"
done
"#,
                target.display()
            );
            let program = folder.path().join("server");
            fs::write(&program, script).unwrap();
            fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
            let mut plugins = Plugins::new(&folder.path().join("data"), |_| {});
            plugins.all[0].grammar = None;
            plugins.all[0].server.as_mut().unwrap().program = program.to_str().unwrap().into();
            plugins.allow("Rust").unwrap();
            Self { folder, plugins }
        }

        fn open(&mut self, file: u32, name: &str) {
            let path = path(&self.folder, name);
            let text = fs::read_to_string(&path).unwrap();
            let path = path.to_str().unwrap().to_owned();
            let opened = Answer::Opened { file: FileId(file), path, text };
            self.plugins.follow(Call::Open { path: name.into() }, opened);
        }

        fn close(&mut self, file: u32) {
            self.plugins.follow(Call::Close { file: FileId(file) }, Answer::Done);
        }

        fn define(&self, file: u32) -> Result<Answer, Problem> {
            let (sender, replies) = std::sync::mpsc::channel();
            self.plugins.ask(FileId(file), Question::Define(0), Later::new(1, sender));
            match replies.recv().unwrap() {
                FromHost::Reply(reply) => reply.result,
                FromHost::Event(event) => panic!("{event:?}"),
            }
        }

        /// Asks until the server runs.
        fn find(&self, file: u32) -> Result<Answer, Problem> {
            let ask = || {
                std::thread::sleep(std::time::Duration::from_millis(10));
                self.define(file)
            };
            let mut results = std::iter::repeat_with(ask).take(2000);
            results.find(|result| *result != Err(Problem::NoServer)).unwrap()
        }

        fn spot(&self, name: &str, position: usize) -> Answer {
            let path = path(&self.folder, name).to_str().unwrap().to_owned();
            Answer::Spots(vec![Spot { path, position }])
        }
    }

    #[cfg(unix)]
    fn path(folder: &tempfile::TempDir, name: &str) -> PathBuf {
        dunce::canonicalize(folder.path().join(name)).unwrap()
    }

    #[cfg(unix)]
    #[test]
    fn a_server_knows_what_is_not_saved_in_another_project() {
        let mut projects = Projects::new("b/lib.rs");
        projects.open(1, "b/lib.rs");
        let change =
            |text: &str| Change::new(vec![text_editor_text::Edit::new(0..0, text)]).unwrap();
        projects.plugins.edit(FileId(1), change("//\n"));
        projects.open(0, "a/lib.rs");
        assert_eq!(projects.find(0), Ok(projects.spot("b/lib.rs", 6)));
        projects.plugins.edit(FileId(1), change("\n"));
        assert_eq!(projects.define(0), Ok(projects.spot("b/lib.rs", 7)));
        projects.close(1);
        assert_eq!(projects.define(0), Ok(projects.spot("b/lib.rs", 3)));
        projects.open(2, "b/lib.rs");
        projects.plugins.edit(FileId(2), change("\n"));
        assert_eq!(projects.define(0), Ok(projects.spot("b/lib.rs", 4)));
    }

    #[cfg(unix)]
    #[test]
    fn a_file_that_a_server_found_stays_with_it() {
        let mut projects = Projects::new("b/lib.rs");
        projects.open(0, "a/lib.rs");
        assert_eq!(projects.find(0), Ok(projects.spot("b/lib.rs", 3)));
        projects.open(1, "b/lib.rs");
        assert_eq!(projects.define(1), Ok(projects.spot("b/lib.rs", 3)));
        assert_eq!(projects.plugins.servers.len(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn one_server_without_files_waits_for_the_next_one() {
        let mut projects = Projects::new("c/lib.rs");
        for (file, name) in ["a/lib.rs", "b/lib.rs", "c/lib.rs"].into_iter().enumerate() {
            projects.open(file.try_into().unwrap(), name);
        }
        projects.find(2).unwrap();
        for (file, left) in [(0, 3), (1, 2), (2, 1)] {
            projects.close(file);
            assert_eq!(projects.plugins.servers.len(), left);
        }
        projects.open(3, "c/lib.rs");
        assert_eq!(projects.define(3), Ok(projects.spot("c/lib.rs", 3)));
        projects.close(3);
        projects.open(4, "a/lib.rs");
        assert_eq!(projects.plugins.servers.len(), 1);
    }
}
