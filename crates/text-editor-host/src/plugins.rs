use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use text_editor_plugin::{ServerProgram, sha256};
use text_editor_protocol::{Answer, Call, Event, FileId, Language, PluginVersion, Problem};
use text_editor_text::{Change, Text};

use crate::allowed::Allowed;
use crate::code::code;
use crate::console::Order;
use crate::environment::{Environment, Environments};
use crate::files::{from_home, system};
use crate::later::Later;
use crate::outlet::Tell;
use crate::packages::Packages;
use crate::painter::{self, Painter};
use crate::plugin::Plugin;
use crate::server::{self, Question, Server, Start};

/// What the servers of a project are known by: the plugin and the folder of the project.
type Key = (String, PathBuf);

struct File {
    path: PathBuf,
    text: Text,
    /// The number of edits so far.
    edits: u64,
    /// The plugin and the folder, if a plugin takes the file.
    key: Option<Key>,
}

impl File {
    fn is_of(&self, plugin: &str) -> bool {
        self.key.as_ref().is_some_and(|(own, _)| own == plugin)
    }

    /// Opens the file with a server of a project. The servers do not hear of a file without a plugin.
    fn open(&self, id: FileId, project: &Key) -> Option<server::Job> {
        let key = self.key.as_ref()?;
        let (path, text) = (self.path.clone(), self.text.clone());
        Some(if key == project {
            server::Job::Open(id, path, text, self.edits)
        } else {
            server::Job::OpenElsewhere(id, path, text)
        })
    }
}

/// The plugins of one window. Each starts with the first file that it takes.
pub struct Plugins {
    all: BTreeMap<String, Plugin>,
    /// What the window wants. A plugin can still wait for its package.
    active: Vec<PluginVersion>,
    packages: Packages,
    tell: Tell,
    allowed: Allowed,
    environments: Environments,
    painters: BTreeMap<String, Painter>,
    /// Each with its place in the list of its plugin.
    servers: BTreeMap<(Key, usize), Server>,
    /// All open files, since a plugin for them can come later.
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
            environments: Environments::new(data),
            painters: BTreeMap::new(),
            servers: BTreeMap::new(),
            files: BTreeMap::new(),
        }
    }

    /// Uses these plugins from now on, and says which packages are missing. An old version goes on
    /// until the package of the new one is there.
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

    /// Takes a package that was missing.
    pub fn take(&mut self, bytes: &[u8]) -> Result<Answer, Problem> {
        let hash = sha256(bytes);
        // The window can have chosen another version since.
        if let Some(version) = self.active.iter().find(|version| version.sha256 == hash).cloned() {
            self.load(&version, bytes);
            self.packages.add(bytes).map_err(system)?;
        }
        Ok(Answer::Done)
    }

    fn load(&mut self, version: &PluginVersion, bytes: &[u8]) {
        let plugin = Plugin::read(bytes).and_then(|plugin| {
            let is_right = plugin.id == version.id;
            if is_right { Ok(plugin) } else { Err(format!("its package has {}", plugin.id)) }
        });
        match plugin {
            Ok(plugin) => self.replace(&version.id, Some(plugin)),
            Err(error) => {
                let PluginVersion { id, version, .. } = version;
                (self.tell)(Event::Notice(format!(
                    "The plugin {id} {version} is refused: {error}"
                )));
            }
        }
    }

    /// Puts a plugin in the place of its old version, and hands it the open files. The
    /// servers go on when the new version has the same ones.
    fn replace(&mut self, id: &str, new: Option<Plugin>) {
        let servers = new.as_ref().map(|plugin| plugin.servers.clone());
        let old = match new {
            Some(plugin) => self.all.insert(id.to_owned(), plugin),
            None => self.all.remove(id),
        };
        let before = old.map(|old| old.servers);
        let keeps_servers = before == servers;
        let count = before.map_or(0, |servers| servers.len());
        if let Some(painter) = self.painters.remove(id) {
            for (file, removed) in painter.end() {
                let Some(edits) = self.files.get(&file).map(|file| file.edits) else { continue };
                (self.tell)(Event::Colors { file, edits, first: 0, removed, lines: Vec::new() });
            }
        }
        if !keeps_servers {
            self.servers.retain(|((plugin, _), _), server| {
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
            if is_old && is_new && keeps_servers {
                self.tell_language(file);
                self.color(file);
                self.ask_first(file);
            } else if is_old || is_new {
                self.leave(file, count);
                self.join(file);
            }
        }
    }

    /// Lets a plugin run programs from now on.
    pub fn allow(&mut self, id: &str, programs: &[String]) -> Result<Answer, Problem> {
        let servers = self.all.get(id).map_or(&[][..], |plugin| &plugin.servers);
        // A new version can want other programs than those that the user has read.
        let wants = |program: &String| servers.iter().any(|server| server.line() == *program);
        if !programs.iter().all(wants) {
            return Err(Problem::UnknownPlugin);
        }
        for program in programs {
            self.allowed.add(id, program).map_err(system)?;
        }
        let files = self.files.values().filter(|file| file.is_of(id));
        let projects: BTreeSet<_> = files.filter_map(|file| file.key.clone()).collect();
        for project in projects {
            self.start(&project);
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
                self.paint(file, painter::Job::Close(file));
                self.tell_servers(|| server::Job::Close(file));
                if let Some(key) = self.files.remove(&file).and_then(|file| file.key) {
                    self.end_unused(&key);
                }
            }
            _ => {}
        }
    }

    /// Starts the servers of a project again when it has another environment than before. A program in
    /// the terminal can have made one.
    pub fn look(&mut self) {
        for project in self.projects() {
            let environment = self.environment(&project);
            let mut servers = self.servers.iter().filter(|((own, _), _)| *own == project);
            if servers.any(|(_, server)| server.environment != environment) {
                self.restart(&project);
            }
        }
    }

    /// The environment that counts for a project of a plugin.
    fn environment(&self, (plugin, root): &Key) -> Option<Environment> {
        self.all.get(plugin)?.interpreter?;
        self.environments.found(root).into_iter().next()
    }

    /// The folder of the project that the environments of a file belong to. A file of another
    /// language has the ones of the code beside it.
    fn code_root(&self, file: FileId) -> Result<PathBuf, Problem> {
        let File { path, key, .. } = self.files.get(&file).ok_or(Problem::UnknownFile)?;
        if let Some((plugin, root)) = key
            && self.all[plugin].interpreter.is_some()
        {
            return Ok(root.clone());
        }
        let plugin = self.all.values().find(|plugin| plugin.interpreter.is_some());
        Ok(root(path, plugin.ok_or(Problem::NoInterpreter)?.roots()))
    }

    /// What it takes to run the code of a file at a selection, which can be a cursor.
    pub fn order(&self, file: FileId, selection: Range<usize>) -> Result<Order, Problem> {
        let File { path, text, key, .. } = self.files.get(&file).ok_or(Problem::UnknownFile)?;
        let key = key.as_ref().filter(|(plugin, _)| self.all[plugin].interpreter.is_some());
        let environment = self.environment(key.ok_or(Problem::NoInterpreter)?);
        let of_path = if cfg!(windows) { "python" } else { "python3" };
        Ok(Order {
            code: code(text, selection)?,
            path: path.display().to_string(),
            python: environment
                .map_or_else(|| of_path.into(), |own| own.python().display().to_string()),
        })
    }

    /// The environment that the user has chosen for the project of a file.
    pub fn chosen_environment(&self, file: FileId) -> Option<Environment> {
        self.environments.chosen(&self.code_root(file).ok()?)
    }

    /// Says which environments there are for a file.
    pub fn environments(&self, file: FileId) -> Result<Answer, Problem> {
        let root = self.code_root(file)?;
        let name = |environment: Environment| {
            let inner = environment.folder.strip_prefix(&root).ok();
            let inner = inner.filter(|inner| !inner.as_os_str().is_empty());
            inner.unwrap_or(&environment.folder).display().to_string()
        };
        let folders = self.environments.found(&root).into_iter().map(name).collect();
        Ok(Answer::Environments { folders, is_chosen: self.environments.chosen(&root).is_some() })
    }

    /// Takes the choice of the user for the project of a file. Its servers start again also for the
    /// same environment, since it can have new packages.
    pub fn use_environment(
        &mut self,
        file: FileId,
        folder: Option<&str>,
    ) -> Result<Answer, Problem> {
        let root = self.code_root(file)?;
        let read = |folder: &str| {
            let folder = std::path::absolute(root.join(from_home(folder))).map_err(system)?;
            // Without a separator at its end.
            let folder: PathBuf = folder.components().collect();
            let lacking = || Problem::NoEnvironment { folder: folder.display().to_string() };
            Environment::read(&folder).ok_or_else(lacking)
        };
        let choice = folder.map(read).transpose()?;
        self.environments.choose(&root, choice.as_ref()).map_err(system)?;
        let mut projects = self.projects();
        projects.retain(|(plugin, own)| *own == root && self.all[plugin].interpreter.is_some());
        for project in projects {
            self.restart(&project);
        }
        self.environments(file)
    }

    /// The projects with a server.
    fn projects(&self) -> BTreeSet<Key> {
        self.servers.keys().map(|(project, _)| project.clone()).collect()
    }

    /// Ends the servers of a project with all that they told, and starts them again.
    fn restart(&mut self, project: &Key) {
        self.servers.retain(|(own, _), server| {
            let stays = own != project;
            if !stays {
                server.silence();
            }
            stays
        });
        let files = self.files.iter().filter(|(_, file)| file.key.as_ref() == Some(project));
        for (&file, File { edits, .. }) in files {
            for server in 0..self.all[&project.0].servers.len() {
                (self.tell)(Event::Faults { file, server, edits: *edits, faults: Vec::new() });
            }
        }
        self.start(project);
    }

    /// Answers a question about a file later. The first server with the task gets it.
    pub fn ask(&self, file: FileId, question: Question, later: Later) {
        let Some(key) = self.files.get(&file).and_then(|file| file.key.as_ref()) else { return };
        let servers = self.all[&key.0].servers.iter().enumerate();
        let mut able = servers.filter(|(_, server)| server.tasks.contains(&question.task()));
        let server = able.find_map(|(place, _)| self.servers.get(&(key.clone(), place)));
        if let Some(server) = server {
            server.send(server::Job::Ask(file, question, later));
        }
    }

    fn open(&mut self, id: FileId, path: PathBuf, text: &str) {
        self.files.insert(id, File { path, text: Text::from(text), edits: 0, key: None });
        self.join(id);
    }

    /// The plugin that takes a file.
    fn owner(&self, path: &Path) -> Option<String> {
        self.all.values().find(|plugin| plugin.takes(path)).map(|plugin| plugin.id.clone())
    }

    /// Hands a file to the plugin that takes it.
    fn join(&mut self, id: FileId) {
        let Some(path) = self.files.get(&id).map(|file| file.path.clone()) else { return };
        let Some(plugin) = self.owner(&path) else { return };
        let root = self.home(&plugin, &path, root(&path, self.all[&plugin].roots()));
        let project = (plugin, root);
        if let Some(file) = self.files.get_mut(&id) {
            file.key = Some(project.clone());
        }
        self.tell_language(id);
        self.color(id);
        self.share(id);
        self.ask_first(id);
        self.start(&project);
    }

    fn tell_language(&self, id: FileId) {
        let key = self.files.get(&id).and_then(|file| file.key.as_ref());
        let language = key.map(|(plugin, _)| &self.all[plugin]).map(|plugin| Language {
            name: plugin.name.clone(),
            runs_code: plugin.interpreter.is_some(),
        });
        (self.tell)(Event::Language { file: id, language });
    }

    /// Asks the user about the programs for a file that are not allowed yet. The window drops a
    /// question of an old version, so a new version asks again.
    fn ask_first(&self, id: FileId) {
        let key = self.files.get(&id).and_then(|file| file.key.as_ref());
        let Some(Plugin { id: plugin, name, servers, .. }) = key.map(|(id, _)| &self.all[id])
        else {
            return;
        };
        let mut programs: Vec<_> = servers.iter().map(ServerProgram::line).collect();
        programs.retain(|program| !self.allowed.has(plugin, program));
        if !programs.is_empty() {
            let (plugin, name) = (plugin.clone(), name.clone());
            (self.tell)(Event::Asks { plugin, name, programs });
        }
    }

    /// Takes a file away from its plugin, with all that the window shows of it. The plugin had this
    /// many servers.
    fn leave(&mut self, id: FileId, servers: usize) {
        self.paint(id, painter::Job::Close(id));
        self.tell_servers(|| server::Job::Close(id));
        if let Some(file) = self.files.get_mut(&id)
            && file.key.take().is_some()
        {
            let edits = file.edits;
            for server in 0..servers {
                (self.tell)(Event::Faults { file: id, server, edits, faults: Vec::new() });
            }
            self.tell_language(id);
        }
    }

    /// Gives a file the colors of its plugin.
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

    /// The folder of the servers for a file. Without a server for its own folder, it is that of one
    /// that led to the file, since a library needs no server of its own.
    fn home(&mut self, plugin: &str, path: &Path, own: PathBuf) -> PathBuf {
        if self.servers.keys().any(|((id, root), _)| id == plugin && *root == own) {
            return own;
        }
        let mut servers = self.servers.iter_mut().filter(|(((id, _), _), _)| id == plugin);
        let found =
            servers.find_map(|(((_, root), _), server)| server.has_found(path).then_some(root));
        found.cloned().unwrap_or(own)
    }

    /// Ends the servers without files, except those of one project. The user can come back to the last
    /// project, and a server needs long to start.
    fn end_unused(&mut self, except: &Key) {
        let files = &self.files;
        let is_used = |key: &_| files.values().any(|file| file.key.as_ref() == Some(key));
        self.servers.retain(|(key, _), _| key == except || is_used(key));
    }

    fn edit(&mut self, id: FileId, change: Change) {
        if let Some(file) = self.files.get_mut(&id) {
            let _ = change.apply(&mut file.text);
            file.edits += 1;
        }
        self.tell_servers(|| server::Job::Edit(id, change.clone()));
        self.paint(id, painter::Job::Edit(id, change));
    }

    /// Hands a file to all servers that run.
    fn share(&self, id: FileId) {
        let Some(file) = self.files.get(&id) else { return };
        for ((project, _), server) in &self.servers {
            file.open(id, project).into_iter().for_each(|job| server.send(job));
        }
    }

    /// Starts the servers of a project that the user allows and that do not run yet. Each one gets
    /// all open files.
    fn start(&mut self, project: &Key) {
        let (plugin, root) = project;
        let environment = self.environment(project);
        for (place, program) in self.all[plugin].servers.iter().enumerate() {
            let key = (project.clone(), place);
            if self.servers.contains_key(&key) || !self.allowed.has(plugin, &program.line()) {
                continue;
            }
            let (program, root, environment) = (program.clone(), root.clone(), environment.clone());
            let start = Start { program, place, root, environment };
            let new = Server::start(start, Arc::clone(&self.tell));
            let jobs = self.files.iter().filter_map(|(id, file)| file.open(*id, project));
            jobs.for_each(|job| new.send(job));
            self.servers.insert(key, new);
        }
        self.end_unused(project);
    }

    fn paint(&self, id: FileId, job: painter::Job) {
        let key = self.files.get(&id).and_then(|file| file.key.as_ref());
        if let Some(painter) = key.and_then(|(plugin, _)| self.painters.get(plugin)) {
            painter.send(job);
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

    #[cfg(unix)]
    use text_editor_plugin::{Interpreter, Task};

    use super::*;
    #[cfg(unix)]
    use crate::environment::tests::make;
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
        let long = std::time::Duration::from_secs(60);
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
            let mut rust = rust();
            rust.grammar = None;
            let program = program.to_str().unwrap().to_owned();
            rust.servers[0].program.clone_from(&program);
            plugins.replace("rust", Some(rust));
            plugins.allow("rust", &[program]).unwrap();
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
        old.servers[0].program = program.to_str().unwrap().into();
        new.servers[0].program = "other".into();
        plugins.replace("rust", Some(old));
        plugins.allow("rust", &[program.to_str().unwrap().into()]).unwrap();
        plugins.open(FileId(0), file, "a");
        let has_faults =
            |event: &Event| matches!(event, Event::Faults { faults, .. } if !faults.is_empty());
        while !has_faults(&told.recv().unwrap()) {}
        plugins.replace("rust", Some(new));
        std::thread::sleep(std::time::Duration::from_secs(1));
        let rest: Vec<_> = told.try_iter().collect();
        let last = rest.iter().rfind(|event| matches!(event, Event::Faults { .. }));
        assert!(!has_faults(last.unwrap()));
    }

    /// A plugin with two servers for each file. The first one tells what names are, the second one
    /// gives the usual form, and both write how many files they got as an error. Each start is a line
    /// of a file, with the environment.
    #[cfg(unix)]
    struct Pair {
        folder: tempfile::TempDir,
        plugins: Plugins,
        told: std::sync::mpsc::Receiver<Event>,
        programs: [String; 2],
    }

    #[cfg(unix)]
    impl Pair {
        fn new() -> Self {
            use std::os::unix::fs::PermissionsExt;
            let folder = tempfile::tempdir().unwrap();
            let place = r#"{"line":0,"character":0}"#;
            let script = format!(
                r#"#!/bin/sh
say() {{ printf 'Content-Length: %d\r\n\r\n%s' "${{#1}}" "$1"; }}
echo "$1 $VIRTUAL_ENV" >> "$0.log"
range='"range":{{"start":{place},"end":{place}}}'
opened=0
while read -r _ length; do
    read -r _
    body=$(dd bs=1 count="${{length%?}}" 2>/dev/null)
    id=${{body#*:}} id=${{id%%,*}} uri=${{body#*'"uri":"'}} uri=${{uri%%\"*}}
    case $body in
    *'"initialize"'*) say '{{"id":0,"result":{{"capabilities":{{}}}}}}' ;;
    *'/hover"'*) say '{{"id":'$id',"result":{{"contents":"'$1'"}}}}' ;;
    *'/formatting"'*) say '{{"id":'$id',"result":[{{'$range',"newText":"'$1'"}}]}}' ;;
    *'/didOpen"'*)
        opened=$((opened + 1))
        fault='{{'$range',"message":"'"$1 $opened"'"}}'
        say '{{"method":"textDocument/publishDiagnostics","params":{{"uri":"'$uri'","diagnostics":['"$fault"']}}}}' ;;
    esac
done
"#
            );
            let program = folder.path().join("server");
            fs::write(&program, script).unwrap();
            fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
            let (sender, told) = std::sync::mpsc::channel();
            let mut plugins = Plugins::new(&folder.path().join("data"), move |event| {
                let _ = sender.send(event);
            });
            let mut rust = rust();
            rust.grammar = None;
            let mut types = rust.servers.remove(0);
            types.program = program.to_str().unwrap().into();
            types.arguments = vec!["types".into()];
            let mut rules = types.clone();
            rules.arguments = vec!["rules".into()];
            types.tasks.retain(|task| *task != Task::Format);
            rules.tasks.retain(|task| *task != Task::Names);
            rust.servers = vec![types, rules];
            rust.interpreter = Some(Interpreter::Python);
            let programs = [&rust.servers[0], &rust.servers[1]].map(ServerProgram::line);
            plugins.replace("rust", Some(rust));
            Self { folder, plugins, told, programs }
        }

        fn open(&mut self, file: u32, name: &str) {
            let path = self.folder.path().join(name);
            self.plugins.open(FileId(file), path, "a");
        }

        fn allow(&mut self, programs: &[usize]) {
            let programs: Vec<_> = programs.iter().map(|&at| self.programs[at].clone()).collect();
            self.plugins.allow("rust", &programs).unwrap();
        }

        /// The next faults of some servers and files, sorted.
        fn faults(&self, count: usize) -> Vec<(usize, u32, String)> {
            let faults = std::iter::from_fn(|| {
                let long = std::time::Duration::from_secs(20);
                Some(self.told.recv_timeout(long).unwrap())
            });
            let faults = faults.filter_map(|event| match event {
                Event::Faults { file, server, faults, .. } => {
                    let texts: Vec<_> = faults.into_iter().map(|fault| fault.message).collect();
                    Some((server, file.0, texts.concat()))
                }
                _ => None,
            });
            let mut faults: Vec<_> = faults.take(count).collect();
            faults.sort();
            faults
        }

        /// The last starts of both servers, sorted.
        fn starts(&self) -> Vec<String> {
            let log = fs::read_to_string(self.folder.path().join("server.log")).unwrap();
            let mut starts: Vec<_> = log.lines().rev().take(2).map(str::to_owned).collect();
            starts.sort();
            starts
        }

        fn ask(&self, question: Question) -> Result<Answer, Problem> {
            let (sender, replies) = std::sync::mpsc::channel();
            self.plugins.ask(FileId(0), question, Later::new(1, sender));
            match replies.recv().unwrap() {
                FromHost::Reply(reply) => reply.result,
                FromHost::Event(event) => panic!("{event:?}"),
            }
        }
    }

    #[cfg(unix)]
    fn fault(server: usize, file: u32, text: &str) -> (usize, u32, String) {
        (server, file, text.to_owned())
    }

    #[cfg(unix)]
    #[test]
    fn two_servers_share_the_work_on_a_file() {
        let mut pair = Pair::new();
        pair.open(0, "a.rs");
        let asks: Vec<_> = pair.told.try_iter().collect();
        let (plugin, name) = ("rust".into(), "Rust".into());
        let programs = pair.programs.to_vec();
        assert!(asks.contains(&Event::Asks { plugin, name, programs }), "{asks:?}");
        pair.allow(&[0, 1]);
        assert_eq!(pair.faults(2), [fault(0, 0, "types 1"), fault(1, 0, "rules 1")]);
        let title = "types".to_owned();
        let text = title.clone();
        let description = Ok(Answer::Description { title, text });
        assert_eq!(pair.ask(Question::Describe(0)), description);
        let change = Change::new(vec![text_editor_text::Edit::new(0..0, "rules")]).unwrap();
        assert_eq!(pair.ask(Question::Format), Ok(Answer::Change(change)));
        pair.plugins.replace("rust", None);
        assert_eq!(pair.faults(2), [fault(0, 0, ""), fault(1, 0, "")]);
    }

    #[cfg(unix)]
    #[test]
    fn a_server_that_is_allowed_later_changes_nothing_for_the_other() {
        let mut pair = Pair::new();
        pair.open(0, "a.rs");
        pair.allow(&[1]);
        assert_eq!(pair.faults(1), [fault(1, 0, "rules 1")]);
        assert_eq!(pair.ask(Question::Describe(0)), Err(Problem::NoServer));
        let again: Vec<_> = pair.told.try_iter().collect();
        assert_eq!(again, []);
        pair.open(1, "b.rs");
        assert_eq!(pair.faults(1), [fault(1, 1, "rules 2")]);
        pair.allow(&[0]);
        assert_eq!(pair.faults(2), [fault(0, 0, "types 1"), fault(0, 1, "types 2")]);
        pair.open(2, "c.rs");
        assert_eq!(pair.faults(2), [fault(0, 2, "types 3"), fault(1, 2, "rules 3")]);
        assert_eq!(pair.plugins.servers.len(), 2);
    }

    #[cfg(unix)]
    #[test]
    fn servers_start_again_for_a_new_environment() {
        let mut pair = Pair::new();
        pair.open(0, "a.rs");
        pair.allow(&[0, 1]);
        pair.faults(2);
        pair.plugins.look();
        assert_eq!(pair.told.try_iter().count(), 0);
        let folder = pair.folder.path().join(".venv");
        make(&folder, true);
        for _ in 0..2 {
            pair.plugins.look();
        }
        let again =
            [fault(0, 0, ""), fault(0, 0, "types 1"), fault(1, 0, ""), fault(1, 0, "rules 1")];
        assert_eq!(pair.faults(4), again);
        assert_eq!(pair.told.try_iter().count(), 0);
        assert_eq!(pair.starts(), starts(&folder));
    }

    #[cfg(unix)]
    fn starts(folder: &Path) -> [String; 2] {
        ["rules", "types"].map(|server| format!("{server} {}", folder.display()))
    }

    #[cfg(unix)]
    #[test]
    fn servers_start_again_with_each_choice() {
        let mut pair = Pair::new();
        pair.open(0, "a.rs");
        pair.allow(&[0, 1]);
        pair.faults(2);
        let folder = pair.folder.path().join("other");
        make(&folder, true);
        for _ in 0..2 {
            let answer = pair.plugins.use_environment(FileId(0), Some("other/"));
            let folders = vec!["other".to_owned()];
            assert_eq!(answer, Ok(Answer::Environments { folders, is_chosen: true }));
            pair.faults(4);
            assert_eq!(pair.starts(), starts(&folder));
        }
        pair.plugins.look();
        assert_eq!(pair.told.try_iter().count(), 0);
        fs::remove_file(folder.join("pyvenv.cfg")).unwrap();
        pair.plugins.look();
        assert_eq!(pair.faults(4).len(), 4);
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
