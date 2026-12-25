use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use text_editor_plugin::{ServerProgram, sha256};
use text_editor_protocol::{
    Answer, Call, Event, FileId, Language, PluginVersion, Problem, Project, ServerId, Service,
};
use text_editor_text::{Change, Text};

use crate::allowed::Allowed;
use crate::files::system;
use crate::later::Later;
use crate::outlet::Tell;
use crate::packages::Packages;
use crate::painter::{self, Painter};
use crate::plugin::Plugin;
use crate::server::{self, Question, Server};
use crate::trusted::{Trusted, has_inner_projects, project};

/// The plugin ID and the root folder of the project, which identify a language server.
type Key = (String, PathBuf);

struct File {
    path: PathBuf,
    text: Text,
    /// The number of edits since the file was opened.
    edits: u64,
    /// The plugin ID and the project root, if a plugin supports the file.
    key: Option<Key>,
}

impl File {
    fn is_of(&self, plugin: &str) -> bool {
        self.key.as_ref().is_some_and(|(own, _)| own == plugin)
    }
}

/// The restarts of a language server after its unexpected ends.
#[derive(Default)]
struct Restarts {
    times: Vec<Instant>,
    /// The server ended too often, and stays off.
    is_off: bool,
}

impl Restarts {
    /// The maximum number of restarts within [`Self::SPAN`].
    const MOST: usize = 3;
    const SPAN: Duration = Duration::from_secs(600);

    /// Counts a restart, or turns the server off if too many came before.
    fn count(&mut self, now: Instant) {
        self.times.retain(|time| now.duration_since(*time) < Self::SPAN);
        self.is_off = self.is_off || self.times.len() >= Self::MOST;
        if !self.is_off {
            self.times.push(now);
        }
    }
}

/// The plugins of one window. The highlighter and the language server of a plugin start with its
/// first file.
pub struct Plugins {
    all: BTreeMap<String, Plugin>,
    /// The versions that the window has chosen. Some of their packages can still be missing.
    active: Vec<PluginVersion>,
    packages: Packages,
    tell: Tell,
    allowed: Allowed,
    trusted: Trusted,
    painters: BTreeMap<String, Painter>,
    servers: BTreeMap<Key, Server>,
    /// The ID of the last server.
    last: ServerId,
    restarts: BTreeMap<Key, Restarts>,
    /// All open files, because a plugin for them can be installed later.
    files: BTreeMap<FileId, File>,
}

impl Plugins {
    pub fn new(data: &Path, tell: impl Fn(Event) + Send + Sync + 'static) -> Self {
        Self {
            all: BTreeMap::new(),
            active: Vec::new(),
            packages: Packages::new(data),
            tell: Arc::new(tell),
            allowed: Allowed::new(data),
            trusted: Trusted::new(data),
            painters: BTreeMap::new(),
            servers: BTreeMap::new(),
            last: ServerId(0),
            restarts: BTreeMap::new(),
            files: BTreeMap::new(),
        }
    }

    /// Activates these plugins and returns the hashes of the missing packages. An old version stays
    /// active until the package of the new one arrives.
    pub fn choose(&mut self, active: Vec<PluginVersion>) -> Answer {
        let is_gone = |id: &&String| active.iter().all(|plugin| plugin.id != **id);
        let gone: Vec<_> = self.all.keys().filter(is_gone).cloned().collect();
        for id in gone {
            self.replace(&id, None);
        }
        self.active.clone_from(&active);
        let mut lacking = Vec::new();
        for version in active {
            if self.all.get(&version.id).is_some_and(|plugin| plugin.hash == version.sha256) {
                continue;
            }
            match self.packages.get(&version.sha256) {
                Some(bytes) => self.load(&version, &bytes),
                None => lacking.push(version.sha256),
            }
        }
        Answer::Lacking(lacking)
    }

    /// Loads and stores a package that was missing.
    pub fn take(&mut self, bytes: &[u8]) -> Result<Answer, Problem> {
        let hash = sha256(bytes);
        // The window can have chosen another version in the meantime.
        if let Some(version) = self.active.iter().find(|version| version.sha256 == hash).cloned() {
            self.load(&version, bytes);
            self.packages.add(bytes).map_err(system)?;
        }
        Ok(Answer::Done)
    }

    fn load(&mut self, version: &PluginVersion, bytes: &[u8]) {
        let plugin = Plugin::read(bytes).and_then(|plugin| {
            let is_right = plugin.id == version.id;
            if is_right {
                Ok(plugin)
            } else {
                Err(format!("its package contains the plugin {}", plugin.id))
            }
        });
        match plugin {
            Ok(plugin) => self.replace(&version.id, Some(plugin)),
            Err(error) => {
                let PluginVersion { id, version, .. } = version;
                (self.tell)(Event::Notice(format!(
                    "Could not load the {id} plugin {version}: {error}"
                )));
            }
        }
    }

    /// Replaces a plugin with a new version, or removes it, and updates the open files. The
    /// language servers keep running if their configuration is the same.
    fn replace(&mut self, id: &str, new: Option<Plugin>) {
        let server = new.as_ref().and_then(|plugin| plugin.server.clone());
        let old = match new {
            Some(plugin) => self.all.insert(id.to_owned(), plugin),
            None => self.all.remove(id),
        };
        let keeps_server = old.is_some_and(|old| old.server == server);
        if let Some(painter) = self.painters.remove(id) {
            for (file, removed) in painter.end() {
                let Some(edits) = self.files.get(&file).map(|file| file.edits) else { continue };
                (self.tell)(Event::Colors { file, edits, first: 0, removed, lines: Vec::new() });
            }
        }
        if !keeps_server {
            self.restarts.retain(|(plugin, _), _| plugin != id);
            self.servers.retain(|(plugin, _), server| {
                let stays = plugin != id;
                if !stays {
                    server.silence();
                }
                stays
            });
        }
        let files: Vec<_> = self.files.keys().copied().collect();
        for file in files {
            let Some(open) = self.files.get(&file) else { continue };
            let (is_old, is_new) = (open.is_of(id), self.owner(&open.path).as_deref() == Some(id));
            if is_old && is_new && keeps_server {
                self.tell_language(file);
                self.color(file);
                self.ask_first(file);
            } else if is_old || is_new {
                self.leave(file);
                self.join(file);
            }
        }
    }

    /// Allows a plugin to run a program. If the program is its language server, the server starts
    /// for the open files.
    pub fn allow(&mut self, id: &str, program: &str) -> Result<Answer, Problem> {
        let plugin = self.all.get(id).ok_or(Problem::UnknownPlugin)?;
        let is_server = plugin.server.as_ref().is_some_and(|server| server.program == program);
        // A new version of the plugin can need another program than the one that the user has
        // approved.
        if !is_server && plugin.tests.as_ref().is_none_or(|tests| tests.program != program) {
            return Err(Problem::UnknownPlugin);
        }
        self.allowed.add(id, program).map_err(system)?;
        if !is_server {
            return Ok(Answer::Done);
        }
        let files = self.files.iter().filter(|(_, file)| file.is_of(id));
        let files: Vec<_> = files.map(|(file, _)| *file).collect();
        for file in files {
            self.serve(file);
        }
        Ok(Answer::Done)
    }

    /// Trusts a project, and starts the language servers of its open files.
    pub fn trust(&mut self, project: &Project) -> Result<Answer, Problem> {
        let folder = self.trusted.add(project).map_err(system)?;
        let waits = |key: &Key| {
            !self.servers.contains_key(key) && self.is_allowed(key) && self.obstacle(key).is_none()
        };
        let files = self.files.iter().filter(|(_, file)| file.key.as_ref().is_some_and(waits));
        let files: Vec<_> = files.map(|(file, _)| *file).collect();
        for file in files {
            self.serve(file);
        }
        Ok(Answer::Path(folder))
    }

    fn is_allowed(&self, (plugin, _): &Key) -> bool {
        let server = self.all[plugin].server.as_ref();
        server.is_some_and(|server| self.allowed.has(plugin, &server.program))
    }

    /// Returns the event for the window if the user must trust a folder before the language server
    /// starts, because a server can run the code of its project.
    fn obstacle(&self, (plugin, root): &Key) -> Option<Event> {
        let ServerProgram { program, roots, .. } = self.all[plugin].server.as_ref()?;
        let project = project(root, roots);
        if !self.trusted.covers(&project) {
            return Some(Event::AsksTrust { project, program: program.clone() });
        }
        if project.has_subfolders || !has_inner_projects(root, roots) {
            return None;
        }
        let all = Project { has_subfolders: true, ..project };
        let notice = || {
            format!(
                "{program} is off for the files in {}, because a subfolder has a project that is \
                 not trusted. Run trust-folder to trust the subfolders too",
                all.folder
            )
        };
        (!self.trusted.covers(&all)).then(|| Event::Notice(notice()))
    }

    /// Forwards a successful call to the plugin of its file.
    pub fn follow(&mut self, call: Call, answer: Answer) {
        match (call, answer) {
            (call, Answer::Opened { file, path, text }) => {
                self.open(file, path.into(), &text);
                if matches!(call, Call::SaveAs { .. }) {
                    self.saved(file);
                }
            }
            (Call::Replace { file, text, edits }, _) => self.replace_text(file, &text, edits),
            (Call::Save { file, .. } | Call::SaveAs { file: Some(file), .. }, _) => {
                self.saved(file);
            }
            (Call::Close { file }, _) => {
                self.paint(file, painter::Job::Close(file));
                self.tell_servers(|| server::Job::Close(file));
                if let Some(key) = self.files.remove(&file).and_then(|file| file.key) {
                    self.end_unused(&key);
                }
            }
            _ => {}
        }
    }

    /// Sends a request to the language server of a file. Without a server, `later` is dropped,
    /// which sends an error.
    pub fn ask(&self, file: FileId, question: Question, later: Later) {
        let key = self.files.get(&file).and_then(|file| file.key.as_ref());
        if let Some(server) = key.and_then(|key| self.servers.get(key)) {
            server.send(server::Job::Ask(file, question, later));
        }
    }

    /// Replies with the command that runs the test at a position, or all tests in the folder.
    pub fn test(&self, id: FileId, at: Option<usize>, later: Later) {
        let tested = self.files.get(&id).and_then(|file| {
            let plugin = &self.all[&file.key.as_ref()?.0];
            Some((file, plugin, plugin.tests.clone()?))
        });
        let Some((file, plugin, tests)) = tested else {
            let none = "No plugin defines a test command for this file";
            return later.answer(Err(Problem::System(none.into())));
        };
        let program = tests.program;
        if !self.allowed.has(&plugin.id, &program) {
            let (plugin, name) = (plugin.id.clone(), plugin.name.clone());
            return later.answer(Err(Problem::NotAllowed { plugin, name, program }));
        }
        let roots = plugin.server.as_ref().map_or(&[][..], |server| &server.roots);
        let project = project(&root(&file.path, roots), roots);
        if !self.trusted.covers(&project) {
            return later.answer(Err(Problem::NotTrusted { project, program }));
        }
        let command =
            |words: Vec<String>| Answer::Command(std::iter::once(program).chain(words).collect());
        let Some(position) = at else { return later.answer(Ok(command(tests.all))) };
        let later = later.or(Problem::System("The highlighter ended unexpectedly".into()));
        let name = file.path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let found = Box::new(move |test: Result<&str, String>| {
            later.answer(test.map_err(Problem::System).map(|test| {
                let put = |word: &String| word.replace("{file}", &name).replace("{name}", test);
                command(tests.one.iter().map(put).collect())
            }));
        });
        self.paint(id, painter::Job::Test(id, position, found));
    }

    fn open(&mut self, id: FileId, path: PathBuf, text: &str) {
        self.files.insert(id, File { path, text: Text::from(text), edits: 0, key: None });
        self.join(id);
    }

    /// Returns the ID of the plugin that supports a file.
    fn owner(&self, path: &Path) -> Option<String> {
        self.all.values().find(|plugin| plugin.takes(path)).map(|plugin| plugin.id.clone())
    }

    /// Assigns a file to the plugin that supports it.
    fn join(&mut self, id: FileId) {
        let Some(path) = self.files.get(&id).map(|file| file.path.clone()) else { return };
        let Some(plugin) = self.owner(&path) else { return };
        let roots = self.all[&plugin].server.as_ref().map_or(&[][..], |server| &server.roots);
        let root = self.home(&plugin, &path, root(&path, roots));
        if let Some(file) = self.files.get_mut(&id) {
            file.key = Some((plugin, root));
        }
        self.tell_language(id);
        self.color(id);
        if self.ask_first(id) {
            self.tell_service(id);
        } else {
            self.serve(id);
        }
    }

    fn tell_language(&self, id: FileId) {
        let key = self.files.get(&id).and_then(|file| file.key.as_ref());
        let plugin = key.map(|(plugin, _)| &self.all[plugin]);
        let language = plugin.map(|plugin| Language {
            name: plugin.name.clone(),
            comment: plugin.comment.clone(),
            indent: plugin.indent.clone(),
        });
        (self.tell)(Event::Language { file: id, language });
    }

    /// Reports the language server of a file to the window, or the reason why it is off.
    fn tell_service(&self, id: FileId) {
        let Some(key) = self.files.get(&id).and_then(|file| file.key.as_ref()) else { return };
        let Some(ServerProgram { program, .. }) = &self.all[&key.0].server else { return };
        let service = if let Some(server) = self.servers.get(key) {
            Service::Server(server.id)
        } else if !self.is_allowed(key) {
            Service::NotAllowed
        } else if self.obstacle(key).is_some() {
            Service::NotTrusted
        } else {
            Service::Off
        };
        (self.tell)(Event::Service { file: id, program: program.clone(), service });
    }

    /// Asks the user whether the language server of a file may run, unless its program is already
    /// allowed. Returns whether it asked. The window discards the question of an old plugin
    /// version, so a new version asks again.
    fn ask_first(&self, id: FileId) -> bool {
        let key = self.files.get(&id).and_then(|file| file.key.as_ref());
        let Some(Plugin { id: plugin, name, server: Some(server), .. }) =
            key.map(|(plugin, _)| &self.all[plugin])
        else {
            return false;
        };
        let must_ask = !self.allowed.has(plugin, &server.program);
        if must_ask {
            let (plugin, name) = (plugin.clone(), name.clone());
            (self.tell)(Event::Asks { plugin, name, program: server.program.clone() });
        }
        must_ask
    }

    /// Removes a file from its plugin, and clears its highlights, diagnostics and language in the
    /// window.
    fn leave(&mut self, id: FileId) {
        self.paint(id, painter::Job::Close(id));
        self.tell_servers(|| server::Job::Close(id));
        if let Some(file) = self.files.get_mut(&id)
            && file.key.take().is_some()
        {
            (self.tell)(Event::Faults { file: id, edits: file.edits, faults: Vec::new() });
            self.tell_language(id);
        }
    }

    /// Starts the highlighting of a file, if its plugin has a grammar.
    fn color(&mut self, id: FileId) {
        let Some(file) = self.files.get(&id) else { return };
        let Some((plugin, _)) = &file.key else { return };
        let Some(grammar) = &self.all[plugin].grammar else { return };
        if !self.painters.contains_key(plugin) {
            let new = Painter::start(Arc::clone(grammar), Arc::clone(&self.tell));
            self.painters.insert(plugin.clone(), new);
        }
        self.paint(id, painter::Job::Open(id, file.text.clone(), file.edits));
    }

    /// Returns the project root of the server for a file. If no server runs in `own`, but another
    /// one has returned a position in this file, it returns the root of that server, because a
    /// library does not need its own server.
    fn home(&mut self, plugin: &str, path: &Path, own: PathBuf) -> PathBuf {
        if self.servers.contains_key(&(plugin.to_owned(), own.clone())) {
            return own;
        }
        let mut servers = self.servers.iter_mut().filter(|((id, _), _)| id == plugin);
        let found = servers.find_map(|((_, root), server)| server.has_found(path).then_some(root));
        found.cloned().unwrap_or(own)
    }

    /// Stops the servers without open files, except one. The user can return to the last project,
    /// and a server takes a long time to start.
    fn end_unused(&mut self, except: &Key) {
        let files = &self.files;
        let is_used = |key: &_| files.values().any(|file| file.key.as_ref() == Some(key));
        self.servers.retain(|key, _| key == except || is_used(key));
    }

    /// Reports to the servers that a document is the same as its file on the disk.
    pub fn saved(&mut self, file: FileId) {
        self.restart(file);
        self.tell_servers(|| server::Job::Save(file));
    }

    /// Replaces the text of a file, and continues with the number of edits in the window.
    fn replace_text(&mut self, id: FileId, text: &str, edits: u64) {
        let text = Text::from(text);
        if let Some(file) = self.files.get_mut(&id) {
            (file.text, file.edits) = (text.clone(), edits);
        }
        self.tell_servers(|| server::Job::Replace(id, text.clone(), edits));
        self.paint(id, painter::Job::Close(id));
        self.paint(id, painter::Job::Open(id, text, edits));
    }

    pub fn edit(&mut self, id: FileId, change: Change) {
        self.restart(id);
        if let Some(file) = self.files.get_mut(&id) {
            let _ = change.apply(&mut file.text);
            file.edits += 1;
        }
        self.tell_servers(|| server::Job::Edit(id, change.clone()));
        self.paint(id, painter::Job::Edit(id, change));
    }

    fn serve(&mut self, id: FileId) {
        let Some(key) = self.files.get(&id).and_then(|file| file.key.clone()) else { return };
        if self.all[&key.0].server.is_none() {
            return;
        }
        if !self.servers.contains_key(&key)
            && let Some(event) = self.obstacle(&key)
        {
            (self.tell)(event);
            return self.tell_service(id);
        }
        let is_off = self.restarts.get(&key).is_some_and(|restarts| restarts.is_off);
        if !is_off && !self.servers.contains_key(&key) {
            self.start(&key);
        }
        let Some(file) = self.files.get(&id) else { return };
        for (other, server) in &self.servers {
            let (path, text) = (file.path.clone(), file.text.clone());
            server.send(if *other == key {
                server::Job::Open(id, path, text, file.edits)
            } else {
                server::Job::OpenElsewhere(id, path, text)
            });
        }
        self.end_unused(&key);
        self.tell_service(id);
    }

    /// Starts a language server, which receives the open files of all other servers.
    fn start(&mut self, key: &Key) {
        let Some(server) = self.all[&key.0].server.clone() else { return };
        let tell = Arc::clone(&self.tell);
        self.last.0 += 1;
        let new = Server::start(self.last, server, key.1.clone(), tell);
        let is_elsewhere = |file: &File| file.key.as_ref().is_some_and(|other| other != key);
        for (id, file) in self.files.iter().filter(|(_, file)| is_elsewhere(file)) {
            new.send(server::Job::OpenElsewhere(*id, file.path.clone(), file.text.clone()));
        }
        self.servers.insert(key.clone(), new);
    }

    /// Restarts the language server of a file with all of its files, if it has ended unexpectedly.
    /// After [`Restarts::MOST`] restarts in a short time, the server stays off.
    fn restart(&mut self, id: FileId) {
        let key = self.files.get(&id).and_then(|file| file.key.as_ref());
        let key = key.filter(|key| self.servers.get(*key).is_some_and(Server::has_ended)).cloned();
        let Some(key) = key else { return };
        let Some(ServerProgram { program, .. }) = &self.all[&key.0].server else { return };
        let restarts = self.restarts.entry(key.clone()).or_default();
        if restarts.is_off {
            return;
        }
        restarts.count(Instant::now());
        if restarts.is_off {
            let ends = Restarts::MOST + 1;
            return (self.tell)(Event::Notice(format!(
                "{program} ended {ends} times and stays off until you restart the editor"
            )));
        }
        (self.tell)(Event::Notice(format!("{program} ended and was restarted")));
        self.start(&key);
        let own = self.files.iter().filter(|(_, file)| file.key.as_ref() == Some(&key));
        for (id, file) in own {
            let (path, text) = (file.path.clone(), file.text.clone());
            self.servers[&key].send(server::Job::Open(*id, path, text, file.edits));
            self.tell_service(*id);
        }
    }

    fn paint(&self, id: FileId, job: painter::Job) {
        let key = self.files.get(&id).and_then(|file| file.key.as_ref());
        if let Some(painter) = key.and_then(|(plugin, _)| self.painters.get(plugin)) {
            painter.send(job);
        }
    }

    /// Sends a job to every server, because one server can return positions in the files of
    /// another.
    fn tell_servers(&self, job: impl Fn() -> server::Job) {
        for server in self.servers.values() {
            server.send(job());
        }
    }
}

/// Returns the nearest parent folder with one of these names in it, or else the folder of the file.
/// An earlier name takes precedence over a nearer folder.
fn root(path: &Path, names: &[String]) -> PathBuf {
    let folder = path.parent().unwrap_or(path);
    let nearest = |name: &String| folder.ancestors().find(|folder| folder.join(name).exists());
    names.iter().find_map(nearest).unwrap_or(folder).to_owned()
}

#[cfg(test)]
mod tests {
    use std::fs;

    #[cfg(unix)]
    use text_editor_protocol::{FromHost, ServerState, Spot};

    use super::*;
    use crate::plugin::tests::{hanging, rust};

    #[test]
    fn a_plugin_that_hangs_can_be_replaced() {
        let folder = tempfile::tempdir().unwrap();
        let (sender, told) = std::sync::mpsc::channel();
        let mut plugins = Plugins::new(folder.path(), move |event| {
            let _ = sender.send(event);
        });
        plugins.replace("rust", Some(hanging()));
        plugins.open(FileId(0), folder.path().join("a.rs"), "// a");
        plugins.replace("rust", Some(rust()));
        let is_color =
            |event: &Event| matches!(event, Event::Colors { lines, .. } if lines[0].len() == 1);
        let long = Duration::from_secs(60);
        while !is_color(&told.recv_timeout(long).unwrap()) {}
    }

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
            let place = r#"{"line":1,"character":0}"#;
            let script = |folder: &tempfile::TempDir| {
                let target = path(folder, target);
                format!(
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
                )
            };
            Self::with(script, |_| {})
        }

        /// The projects with another server, which the function returns for their folder.
        fn with(
            script: impl Fn(&tempfile::TempDir) -> String,
            tell: impl Fn(Event) + Send + Sync + 'static,
        ) -> Self {
            let mut projects = Self::without_trust(script, tell);
            projects.trust("", true).unwrap();
            projects
        }

        fn without_trust(
            script: impl Fn(&tempfile::TempDir) -> String,
            tell: impl Fn(Event) + Send + Sync + 'static,
        ) -> Self {
            use std::os::unix::fs::PermissionsExt;
            let folder = tempfile::tempdir().unwrap();
            for name in ["a", "b", "c"] {
                fs::create_dir(folder.path().join(name)).unwrap();
                fs::write(folder.path().join(name).join("Cargo.toml"), "").unwrap();
                fs::write(folder.path().join(name).join("lib.rs"), "ab\nab\n").unwrap();
            }
            let program = folder.path().join("server");
            fs::write(&program, script(&folder)).unwrap();
            fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
            let mut plugins = Plugins::new(&folder.path().join("data"), tell);
            let mut rust = rust();
            rust.grammar = None;
            let program = program.to_str().unwrap().to_owned();
            rust.server.as_mut().unwrap().program.clone_from(&program);
            plugins.replace("rust", Some(rust));
            plugins.allow("rust", &program).unwrap();
            Self { folder, plugins }
        }

        fn open(&mut self, file: u32, name: &str) {
            let path = path(&self.folder, name);
            let text = fs::read_to_string(&path).unwrap();
            let path = path.to_str().unwrap().to_owned();
            let opened = Answer::Opened { file: FileId(file), path, text };
            self.plugins.follow(Call::Open { path: name.into() }, opened);
        }

        fn project(&self, name: &str, has_subfolders: bool) -> Project {
            Project { folder: path(&self.folder, name).to_str().unwrap().into(), has_subfolders }
        }

        fn trust(&mut self, name: &str, has_subfolders: bool) -> Result<Answer, Problem> {
            self.plugins.trust(&self.project(name, has_subfolders))
        }

        fn close(&mut self, file: u32) {
            self.plugins.follow(Call::Close { file: FileId(file) }, Answer::Done);
        }

        fn save(&mut self, file: u32) {
            let save = Call::Save { file: FileId(file), overwrite: false };
            self.plugins.follow(save, Answer::Done);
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
                std::thread::sleep(Duration::from_millis(10));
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
    fn a_server_that_was_replaced_tells_nothing_more() {
        use std::os::unix::fs::PermissionsExt;
        let folder = tempfile::tempdir().unwrap();
        let file = path(&folder, ".").join("a.rs");
        let place = r#"{"line":0,"character":0}"#;
        let faults = format!(
            r#"{{"method":"textDocument/publishDiagnostics","params":{{"uri":"file://{}","diagnostics":[{{"range":{{"start":{place},"end":{place}}},"severity":1,"message":"a"}}]}}}}"#,
            file.display()
        );
        let said = |text: &str| format!("Content-Length: {}\r\n\r\n{text}", text.len());
        let greeting = said(r#"{"id":0,"result":{"capabilities":{}}}"#);
        let output = folder.path().join("output");
        fs::write(&output, greeting + &said(&faults).repeat(20000)).unwrap();
        let script = format!("#!/bin/sh\ncat '{}'\nexec sleep 60\n", output.display());
        let program = folder.path().join("server");
        fs::write(&program, script).unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
        let (sender, told) = std::sync::mpsc::channel();
        let mut plugins = Plugins::new(&folder.path().join("data"), move |event| {
            let _ = sender.send(event);
        });
        let mut old = rust();
        old.grammar = None;
        let mut new = old.clone();
        old.server.as_mut().unwrap().program = program.to_str().unwrap().into();
        new.server.as_mut().unwrap().program = "other".into();
        plugins.replace("rust", Some(old));
        plugins.allow("rust", program.to_str().unwrap()).unwrap();
        let here = path(&folder, ".").to_str().unwrap().to_owned();
        plugins.trust(&Project { folder: here, has_subfolders: false }).unwrap();
        plugins.open(FileId(0), file, "a");
        let has_faults =
            |event: &Event| matches!(event, Event::Faults { faults, .. } if !faults.is_empty());
        while !has_faults(&told.recv().unwrap()) {}
        plugins.replace("rust", Some(new));
        std::thread::sleep(Duration::from_secs(1));
        let rest: Vec<_> = told.try_iter().collect();
        let last = rest.iter().rfind(|event| matches!(event, Event::Faults { .. }));
        assert!(!has_faults(last.unwrap()));
    }

    #[test]
    fn a_server_restarts_three_times_in_ten_minutes() {
        let start = Instant::now();
        let mut restarts = Restarts::default();
        let mut count = |minutes: u64| {
            restarts.count(start + Duration::from_secs(60 * minutes));
            !restarts.is_off
        };
        let results = [0, 1, 9, 10, 11, 18, 40, 41].map(&mut count);
        assert_eq!(results, [true, true, true, true, true, false, false, false]);
    }

    /// A server that logs its messages and fails at a save.
    #[cfg(unix)]
    fn failing_server(folder: &tempfile::TempDir) -> String {
        format!(
            r#"#!/bin/sh
while read -r _ length; do
    read -r _
    body=$(dd bs=1 count="${{length%?}}" 2>/dev/null)
    printf '%s\n' "$body" >> '{}'
    case $body in
        *'Document/didSave'*) echo 'out of memory' >&2; exit 1 ;;
        '{{"id":'*) id=${{body#*:}}; answer='{{"id":'${{id%%,*}}',"result":null}}'
            printf 'Content-Length: %d\r\n\r\n%s' "${{#answer}}" "$answer" ;;
    esac
done
"#,
            folder.path().join("log").display()
        )
    }

    /// The projects with this server. The function waits for its next notice.
    #[cfg(unix)]
    fn with_failing_server() -> (Projects, impl Fn() -> String) {
        let (sender, told) = std::sync::mpsc::channel();
        let projects = Projects::with(failing_server, move |event| {
            let _ = sender.send(event);
        });
        let program = format!("{} ", projects.folder.path().join("server").display());
        let notice = move || {
            let mut events = std::iter::from_fn(|| told.recv_timeout(Duration::from_secs(60)).ok());
            let text = events.find_map(|event| match event {
                Event::Notice(text) => Some(text),
                _ => None,
            });
            text.unwrap().strip_prefix(&program).unwrap().to_owned()
        };
        (projects, notice)
    }

    #[cfg(unix)]
    #[test]
    fn a_server_that_ended_restarts_with_its_files_at_the_next_edit() {
        let (mut projects, notice) = with_failing_server();
        fs::write(projects.folder.path().join("a/b.rs"), "cd").unwrap();
        for (file, name) in ["a/lib.rs", "a/b.rs", "b/lib.rs"].into_iter().enumerate() {
            projects.open(file.try_into().unwrap(), name);
        }
        let change =
            |text: &str| Change::new(vec![text_editor_text::Edit::new(0..0, text)]).unwrap();
        projects.plugins.edit(FileId(0), change("x"));
        assert_ne!(projects.find(0), Err(Problem::NoServer));
        // The server of the other project writes to the same log.
        assert_ne!(projects.find(2), Err(Problem::NoServer));
        projects.save(0);
        assert_eq!(notice(), "is not running: out of memory");
        fs::remove_file(projects.folder.path().join("log")).unwrap();
        // An edit in another project does not concern this server.
        projects.plugins.edit(FileId(2), change("x"));
        assert_eq!(projects.define(0), Err(Problem::NoServer));
        projects.plugins.edit(FileId(1), change("y"));
        assert_eq!(notice(), "ended and was restarted");
        assert_ne!(projects.find(0), Err(Problem::NoServer));
        let log = fs::read_to_string(projects.folder.path().join("log")).unwrap();
        let parts = |part: &str| -> Vec<_> {
            log.lines().filter(|line| line.contains(part)).map(str::to_owned).collect()
        };
        let opened = parts("didOpen");
        assert_eq!(opened.len(), 2);
        assert!(opened[0].contains(r#""text":"xab\nab\n""#), "{opened:?}");
        assert!(opened[0].contains(r#""version":1"#), "{opened:?}");
        assert!(opened[1].contains(r#""text":"cd""#), "{opened:?}");
        let changed = parts("a/b.rs").into_iter().filter(|line| line.contains("didChange"));
        assert_eq!(changed.count(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn a_server_that_ends_too_often_stays_off() {
        let (mut projects, notice) = with_failing_server();
        projects.open(0, "a/lib.rs");
        projects.open(1, "b/lib.rs");
        projects.save(0);
        assert_eq!(notice(), "is not running: out of memory");
        for _ in 0..3 {
            projects.save(0);
            assert_eq!(notice(), "ended and was restarted");
            assert_eq!(notice(), "is not running: out of memory");
        }
        projects.save(0);
        let off = "ended 4 times and stays off until you restart the editor";
        assert_eq!(notice(), off);
        projects.save(0);
        // Not even closing all its files starts it again.
        projects.close(0);
        projects.close(1);
        projects.open(2, "b/lib.rs");
        projects.open(3, "a/lib.rs");
        assert_ne!(projects.find(2), Err(Problem::NoServer));
        assert_eq!(projects.define(3), Err(Problem::NoServer));
        // The server of the other project has its own count.
        projects.save(2);
        assert_eq!(notice(), "is not running: out of memory");
        projects.save(2);
        assert_eq!(notice(), "ended and was restarted");
    }

    #[cfg(unix)]
    #[test]
    fn a_server_starts_with_its_files_after_the_user_trusts_the_project() {
        let (sender, told) = std::sync::mpsc::channel();
        let mut projects = Projects::without_trust(failing_server, move |event| {
            let _ = sender.send(event);
        });
        fs::write(projects.folder.path().join("a/b.rs"), "cd").unwrap();
        for (file, name) in ["a/lib.rs", "a/b.rs", "b/lib.rs"].into_iter().enumerate() {
            projects.open(file.try_into().unwrap(), name);
        }
        let program = projects.folder.path().join("server").to_str().unwrap().to_owned();
        let questions = |told: &std::sync::mpsc::Receiver<Event>| -> Vec<_> {
            told.try_iter().filter(|event| matches!(event, Event::AsksTrust { .. })).collect()
        };
        let question = |name| {
            let (project, program) = (projects.project(name, true), program.clone());
            Event::AsksTrust { project, program }
        };
        assert_eq!(questions(&told), [question("a"), question("a"), question("b")]);
        assert!(projects.plugins.servers.is_empty());
        assert_eq!(projects.define(0), Err(Problem::NoServer));

        projects.trust("a", true).unwrap();
        assert_eq!(projects.plugins.servers.len(), 1);
        for file in [0, 1] {
            assert_ne!(projects.find(file), Err(Problem::NoServer));
        }
        assert_eq!(projects.define(2), Err(Problem::NoServer));
        let log = fs::read_to_string(projects.folder.path().join("log")).unwrap();
        assert_eq!(log.lines().filter(|line| line.contains("didOpen")).count(), 2);
        assert_eq!(questions(&told), []);
    }

    #[cfg(unix)]
    #[test]
    fn the_window_knows_the_server_of_each_file() {
        let (sender, told) = std::sync::mpsc::channel();
        let mut projects = Projects::without_trust(failing_server, move |event| {
            let _ = sender.send(event);
        });
        let program = projects.folder.path().join("server").to_str().unwrap().to_owned();
        let services = || -> Vec<_> {
            let services = told.try_iter().filter_map(|event| match event {
                Event::Service { file, program: own, service } => {
                    assert_eq!(own, program);
                    Some((file.0, service))
                }
                _ => None,
            });
            services.collect()
        };
        projects.open(0, "a/lib.rs");
        assert_eq!(services(), [(0, Service::NotTrusted)]);
        projects.trust("a", true).unwrap();
        assert_eq!(services(), [(0, Service::Server(ServerId(1)))]);
        projects.open(1, "b/lib.rs");
        assert_eq!(services(), [(1, Service::NotTrusted)]);
        projects.trust("", true).unwrap();
        assert_eq!(services(), [(1, Service::Server(ServerId(2)))]);
        let mut other = rust();
        other.grammar = None;
        other.server.as_mut().unwrap().program.clone_from(&program);
        other.server.as_mut().unwrap().language = "other".into();
        projects.plugins.replace("rust", Some(other));
        let new = [(0, Service::Server(ServerId(3))), (1, Service::Server(ServerId(4)))];
        assert_eq!(services(), new);
        let mut other = rust();
        other.grammar = None;
        projects.plugins.replace("rust", Some(other));
        assert!(told.try_iter().any(|event| {
            matches!(event, Event::Service { program, service: Service::NotAllowed, .. }
                if program == "rust-analyzer")
        }));
    }

    #[cfg(unix)]
    #[test]
    fn a_restarted_server_is_a_new_one_for_its_files() {
        let (sender, told) = std::sync::mpsc::channel();
        let mut projects = Projects::with(failing_server, move |event| {
            let _ = sender.send(event);
        });
        fs::write(projects.folder.path().join("a/b.rs"), "cd").unwrap();
        let wait = |wanted: &Event| {
            while told.recv_timeout(Duration::from_secs(60)).unwrap() != *wanted {}
        };
        let state = |id, state| Event::ServerState { server: ServerId(id), state };
        projects.open(0, "a/lib.rs");
        projects.open(1, "a/b.rs");
        for id in 1..=4 {
            wait(&state(id, ServerState::Ready));
            projects.save(0);
            wait(&state(id, ServerState::Ended));
            projects.save(0);
        }
        // The server stays off, also for a file that is opened later.
        projects.close(0);
        projects.close(1);
        projects.open(2, "b/lib.rs");
        projects.open(3, "a/lib.rs");
        let program = projects.folder.path().join("server").to_str().unwrap().to_owned();
        wait(&Event::Service { file: FileId(3), program, service: Service::Off });
    }

    /// Rust Analyzer loads the projects in the folders below a loose file, and runs their build
    /// scripts.
    #[cfg(unix)]
    #[test]
    fn a_loose_file_starts_no_server_next_to_a_project() {
        let (sender, told) = std::sync::mpsc::channel();
        let mut projects = Projects::without_trust(failing_server, move |event| {
            let _ = sender.send(event);
        });
        fs::write(projects.folder.path().join("loose.rs"), "ab").unwrap();
        projects.open(0, "loose.rs");
        projects.trust("", false).unwrap();
        assert!(projects.plugins.servers.is_empty());
        projects.open(1, "loose.rs");
        let notices = told.try_iter().filter_map(|event| match event {
            Event::Notice(text) => Some(text),
            _ => None,
        });
        assert!(notices.last().unwrap().contains("trust-folder"));
        assert!(projects.plugins.servers.is_empty());
        projects.trust("", true).unwrap();
        assert_ne!(projects.find(0), Err(Problem::NoServer));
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
