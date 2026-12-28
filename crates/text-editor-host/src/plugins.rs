use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use text_editor_plugin::{ServerProgram, sha256};
use text_editor_protocol::{
    Answer, Call, Code, Event, FileId, PluginVersion, Problem, Project, ServerId, Service,
};
use text_editor_text::{Change, Text};

use crate::allowed::{Allowed, holder};
use crate::code::{Excerpt, Syntax, excerpt};
use crate::console::Runner;
use crate::environment::{self, Environment, Environments};
use crate::files::{from_home, system};
use crate::gathering::ask_for_actions;
use crate::later::Later;
use crate::outlet::Tell;
use crate::packages::Packages;
use crate::painter::{self, Painter};
use crate::plugin::Plugin;
use crate::server::{self, Question, Server, Start};
use crate::trusted::{Trusted, has_home, has_inner_projects, project};

/// The plugin ID and the root folder of the project, which identify the language servers of a file.
type Key = (String, PathBuf);
/// One of these servers, with its index in the manifest of the plugin.
type ServerKey = (Key, usize);

/// The place of a project, for the search of its environments.
struct Scope {
    /// The root folder of its language servers.
    root: PathBuf,
    project: Project,
    /// The program name of the interpreter that the plugin needs.
    interpreter: Option<String>,
}

impl Scope {
    /// Whether an environment has the interpreter, or none is needed.
    fn has_interpreter(&self, environment: &Environment) -> bool {
        self.interpreter.as_ref().is_none_or(|own| environment.program(own).is_some())
    }
}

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

    /// Returns the job that opens the file in a server of a project, or `None` for a file without a
    /// plugin.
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

/// The plugins of one window. The highlighter and the language servers of a plugin start with its
/// first file.
pub struct Plugins {
    all: BTreeMap<String, Plugin>,
    /// The versions that the window has chosen. Some of their packages can still be missing.
    active: Vec<PluginVersion>,
    packages: Packages,
    tell: Tell,
    allowed: Allowed,
    trusted: Trusted,
    environments: Environments,
    /// The painters by the ID of the plugin and the index of the grammar.
    painters: BTreeMap<(String, usize), Painter>,
    servers: BTreeMap<ServerKey, Server>,
    /// The ID of the last server.
    last: ServerId,
    restarts: BTreeMap<ServerKey, Restarts>,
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
            environments: Environments::new(data),
            painters: BTreeMap::new(),
            servers: BTreeMap::new(),
            last: ServerId(0),
            restarts: BTreeMap::new(),
            files: BTreeMap::new(),
        }
    }

    pub const fn number_from(&mut self, first: u32) {
        self.last = ServerId(first);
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
            let is_same =
                |own: &Plugin| own.hash == version.sha256 && own.holder == holder(&version);
            if self.all.get(&version.id).is_some_and(is_same) {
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
        match Plugin::read(bytes, version) {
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
    /// language servers keep running if their configuration is the same. A plugin that is installed
    /// again needs each approval again.
    fn replace(&mut self, id: &str, new: Option<Plugin>) {
        let configuration =
            |own: &Plugin| (own.servers.clone(), own.runner.clone(), own.holder.clone());
        let next = new.as_ref().map(configuration);
        let old = match new {
            Some(plugin) => self.all.insert(id.to_owned(), plugin),
            None => self.all.remove(id),
        };
        let keeps_servers = old.as_ref().map(configuration) == next;
        let lost = old.as_ref().and_then(|old| match &next {
            None => Some(id),
            Some((.., holder)) if *holder == old.holder || old.holder == id => None,
            Some(_) => Some(old.holder.as_str()),
        });
        if let Some(Err(error)) = lost.map(|holder| self.allowed.forget(holder)) {
            let notice = format!("The approvals for the {id} plugin were not removed: {error}");
            (self.tell)(Event::Notice(notice));
        }
        let count = old.map_or(0, |old| old.servers.len());
        for (_, painter) in self.painters.extract_if(.., |(plugin, _), _| plugin == id) {
            for (file, removed) in painter.end() {
                let Some(edits) = self.files.get(&file).map(|file| file.edits) else { continue };
                (self.tell)(Event::Colors { file, edits, first: 0, removed, lines: Vec::new() });
            }
        }
        if !keeps_servers {
            self.end_servers(|(plugin, _)| plugin == id);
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

    /// Allows a plugin to run programs. Its language servers start for the open files if they are
    /// among them.
    pub fn allow(&mut self, id: &str, programs: &[String]) -> Result<Answer, Problem> {
        let plugin = self.all.get(id).ok_or(Problem::UnknownPlugin)?;
        let mut known: Vec<_> = plugin.servers.iter().map(ServerProgram::line).collect();
        let has_server = programs.iter().any(|program| known.contains(program));
        known.extend(plugin.tests.iter().map(|tests| tests.program.clone()));
        known.extend(plugin.runner.iter().map(|own| own.interpreter.program.clone()));
        known.extend(plugin.code.iter().flat_map(|code| code.programs.iter().cloned()));
        // A new version of the plugin can need other programs than those that the user has approved.
        if !programs.iter().all(|program| known.contains(program)) {
            return Err(Problem::UnknownPlugin);
        }
        for program in programs {
            self.allowed.add(&plugin.holder, program).map_err(system)?;
        }
        if has_server {
            for file in self.files_of(|(plugin, _)| plugin == id) {
                self.serve(file);
            }
        }
        Ok(Answer::Done)
    }

    /// Returns the package with the code of a plugin and the name for its approvals, if the user has
    /// allowed all its rights and programs.
    pub fn code_of(&self, id: &str) -> Result<([u8; 32], String), Problem> {
        let plugin = self.all.get(id).ok_or(Problem::UnknownPlugin)?;
        let code = plugin.code.as_ref().ok_or(Problem::UnknownPlugin)?;
        let mut rights = code.rights();
        rights.retain(|right| !self.allowed.has_right(&plugin.holder, right));
        let (id, name) = (id.to_owned(), plugin.name.clone());
        if !rights.is_empty() {
            return Err(Problem::RightsMissing { plugin: id, name, rights });
        }
        let mut programs = code.programs.clone();
        programs.retain(|program| !self.allowed.has(&plugin.holder, program));
        if !programs.is_empty() {
            return Err(Problem::NotAllowed { plugin: id, name, programs });
        }
        Ok((plugin.hash, plugin.holder.clone()))
    }

    /// Allows the code of a plugin to use parts of the system. A new version of the plugin can need
    /// others than those that the user has approved.
    pub fn allow_rights(&self, id: &str, rights: &[String]) -> Result<Answer, Problem> {
        let plugin = self.all.get(id).ok_or(Problem::UnknownPlugin)?;
        let known = plugin.code.as_ref().ok_or(Problem::UnknownPlugin)?.rights();
        if !rights.iter().all(|right| known.contains(right)) {
            return Err(Problem::UnknownPlugin);
        }
        for right in rights {
            self.allowed.add_right(&plugin.holder, right).map_err(system)?;
        }
        Ok(Answer::Done)
    }

    /// Trusts a project, and starts the language servers of its open files.
    pub fn trust(&mut self, project: &Project) -> Result<Answer, Problem> {
        let folder = self.trusted.add(project).map_err(system)?;
        let waits = |key: &Key| !self.lacking(key).is_empty() && self.obstacle(key).is_none();
        for file in self.files_of(waits) {
            self.serve(file);
        }
        Ok(Answer::Path(folder))
    }

    /// Returns the indexes of the language servers that must start for a project. These are the ones
    /// that the user has allowed and that have not ended too often.
    fn lacking(&self, key: &Key) -> Vec<usize> {
        let is_lacking = |index: &usize| {
            let own = (key.clone(), *index);
            self.is_allowed(&own)
                && !self.servers.contains_key(&own)
                && self.restarts.get(&own).is_none_or(|restarts| !restarts.is_off)
        };
        (0..self.all[&key.0].servers.len()).filter(is_lacking).collect()
    }

    fn is_allowed(&self, ((plugin, _), index): &ServerKey) -> bool {
        let plugin = &self.all[plugin];
        self.allowed.has(&plugin.holder, &plugin.servers[*index].line())
    }

    /// Returns the event for the window if the user must trust a folder before the language servers
    /// start, because a server can run the code of its project.
    fn obstacle(&self, key: &Key) -> Option<Event> {
        let (plugin, root) = key;
        let plugin = &self.all[plugin];
        let project = self.project(key);
        let programs = || {
            let lacking = self.lacking(key);
            let names = lacking.iter().map(|index| plugin.servers[*index].program.as_str());
            names.collect::<Vec<_>>()
        };
        if !self.trusted.covers(&project) {
            return Some(Event::AsksTrust { project, program: programs().join(" and ") });
        }
        if project.has_subfolders || !has_inner_projects(root, plugin.roots()) {
            return None;
        }
        let all = Project { has_subfolders: true, ..project };
        let notice = || {
            let programs = programs();
            format!(
                "{} {} off for the files in {}, because a subfolder has a project that is not \
                 trusted. Run trust-folder to trust the subfolders too",
                programs.join(" and "),
                if programs.len() == 1 { "is" } else { "are" },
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

    /// Restarts the language servers of the projects whose environment is not the same as before,
    /// for example because a program in the terminal has created one, or has added a server to it.
    pub fn look(&mut self) {
        let is_old = |((project, _), Server { start, .. }): (&ServerKey, &Server)| {
            let environment = self.environment(project);
            let program = Environment::resolve(environment.as_ref(), &start.server.program);
            let is_same = start.environment == environment && start.program == program;
            (!is_same).then(|| project.clone())
        };
        let projects: BTreeSet<_> = self.servers.iter().filter_map(is_old).collect();
        for project in projects {
            self.restart_all(&project);
        }
    }

    /// Returns the environment for the programs of a project. This only reads files. The user must
    /// trust the project before a program from an environment runs. A plugin with an interpreter
    /// only uses an environment without it if the user has selected it.
    fn environment(&self, key: &Key) -> Option<Environment> {
        let scope = self.scope_of(key);
        let (found, is_chosen) = self.environments_of(&scope);
        let first = found.into_iter().next()?;
        (is_chosen || scope.has_interpreter(&first)).then_some(first)
    }

    /// Returns the environments of a project in order of priority, and whether the user has selected
    /// the first one. Environments without the interpreter come after the others.
    fn environments_of(&self, scope: &Scope) -> (Vec<Environment>, bool) {
        let top = Path::new(&scope.project.folder);
        let (mut found, is_chosen) = self.environments.found(&scope.root, top);
        found[usize::from(is_chosen)..].sort_by_key(|own| !scope.has_interpreter(own));
        (found, is_chosen)
    }

    fn scope_of(&self, key: &Key) -> Scope {
        let runner = self.all[&key.0].runner.as_ref();
        let interpreter = runner.map(|own| own.interpreter.program.clone());
        Scope { root: key.1.clone(), project: self.project(key), interpreter }
    }

    /// Returns where to look for the environments of a file. A file without a plugin for its
    /// language has them too.
    fn scope(&self, file: FileId) -> Result<Scope, Problem> {
        let File { path, key, .. } = self.files.get(&file).ok_or(Problem::UnknownFile)?;
        Ok(self.scope_at(path.parent().unwrap_or(path), key.as_ref()))
    }

    /// Returns where to look for the environments of the files in a folder. `key` is the plugin of a
    /// file with its root folder.
    fn scope_at(&self, folder: &Path, key: Option<&Key>) -> Scope {
        let own = key.map(|key| self.scope_of(key));
        if let Some(own) = own.filter(|own| own.interpreter.is_some()) {
            return own;
        }
        // The files of all languages in a project have the same environments.
        let other = self.all.values().find(|plugin| plugin.runner.is_some());
        let plugins = other.into_iter().chain(key.map(|(plugin, _)| &self.all[plugin]));
        let names: Vec<String> = plugins
            .flat_map(|plugin| plugin.roots().iter().cloned())
            .chain(environment::MARKS.map(str::to_owned))
            .collect();
        let root = root_of(folder, &names);
        let project = project(&root, &names);
        Scope { root, project, interpreter: None }
    }

    /// Returns the names of the files that mark the root folder of a project, for all languages.
    pub fn root_names(&self) -> Vec<String> {
        let names = self.all.values().flat_map(|plugin| plugin.roots().iter().cloned());
        names.chain(environment::MARKS.map(str::to_owned)).collect()
    }

    /// Returns the project of a file or folder for the code of a plugin. The user must trust it first,
    /// because the plugin can then read all of its files and run programs in it.
    pub fn project_for(&self, plugin: &str, path: &str) -> Result<Answer, Problem> {
        let name = &self.all.get(plugin).ok_or(Problem::UnknownPlugin)?.name;
        let path = dunce::canonicalize(from_home(path)).map_err(system)?;
        let scope = if path.is_dir() {
            self.scope_at(&path, None)
        } else {
            let owner = self.owner(&path);
            let key = owner.map(|owner| (root(&path, self.all[&owner].roots()), owner));
            self.scope_at(path.parent().unwrap_or(&path), key.map(|(root, id)| (id, root)).as_ref())
        };
        self.check_project(scope.project.clone(), name)?;
        let text = |path: &Path| {
            let text = path.to_str().map(str::to_owned);
            text.ok_or_else(|| Problem::System(format!("{} is not Unicode", path.display())))
        };
        let environment = self.environments_of(&scope).0.into_iter().next();
        let environment = environment.map(|own| text(&own.folder)).transpose()?;
        Ok(Answer::Project { folder: scope.project.folder, path: text(&path)?, environment })
    }

    /// Returns the code of a file in a range, or without a selection the code at the cursor. The user
    /// must allow the interpreter and trust the project first.
    pub fn code(&self, id: FileId, selection: Range<usize>) -> Result<Answer, Problem> {
        let file = self.files.get(&id).ok_or(Problem::UnknownFile)?;
        let (plugin, key) = self.plugin(file).ok_or(Problem::NoInterpreter)?;
        let interpreter = &plugin.runner.as_ref().ok_or(Problem::NoInterpreter)?.interpreter;
        let language = plugin.language(&file.path);
        let syntax = Syntax {
            comment: language.comment.as_deref(),
            block: language.block,
            unfinished: &interpreter.unfinished,
        };
        let Excerpt { text, line } = excerpt(&file.text, selection, syntax)?;
        self.check(file, &interpreter.program)?;
        let own = self.environment(key).and_then(|own| own.program(&interpreter.program));
        let other = interpreter.linux.as_ref().filter(|_| !cfg!(windows));
        let other = || other.unwrap_or(&interpreter.program).into();
        Ok(Answer::Code(Code {
            text,
            line,
            path: file.path.display().to_string(),
            plugin: plugin.id.clone(),
            interpreter: own.unwrap_or_else(other).display().to_string(),
        }))
    }

    /// Returns the interpreter of a plugin.
    pub fn runner(&self, plugin: &str) -> Result<Arc<Runner>, Problem> {
        let runner = self.all.get(plugin).and_then(|plugin| plugin.runner.clone());
        runner.ok_or(Problem::NoInterpreter)
    }

    /// Returns the environment for a terminal in the project of a file, if the user trusts the
    /// project.
    pub fn environment_for_terminal(&self, file: FileId) -> Option<Environment> {
        let scope = self.scope(file).ok()?;
        let is_trusted = self.trusted.covers(&scope.project);
        is_trusted.then(|| self.environments_of(&scope).0)?.into_iter().next()
    }

    /// Returns the environments for a file.
    pub fn environments(&self, file: FileId) -> Result<Answer, Problem> {
        let scope = self.scope(file)?;
        let name = |environment: Environment| {
            let inner = environment.folder.strip_prefix(&scope.root).ok();
            let inner = inner.filter(|inner| !inner.as_os_str().is_empty());
            inner.unwrap_or(&environment.folder).display().to_string()
        };
        let (found, is_chosen) = self.environments_of(&scope);
        Ok(Answer::Environments { folders: found.into_iter().map(name).collect(), is_chosen })
    }

    /// Stores the environment that the user has selected for the project of a file, and restarts the
    /// language servers in its folder. This is also useful for the same environment, which can have
    /// new packages.
    pub fn use_environment(
        &mut self,
        file: FileId,
        folder: Option<&str>,
    ) -> Result<Answer, Problem> {
        let Scope { root, project, .. } = self.scope(file)?;
        self.check_project(project, "Programs of the environment")?;
        let read = |folder: &str| {
            let folder = std::path::absolute(root.join(from_home(folder))).map_err(system)?;
            // The components do not have a separator at the end.
            let folder: PathBuf = folder.components().collect();
            let lacking = || Problem::NoEnvironment { folder: folder.display().to_string() };
            Environment::read(&folder).ok_or_else(lacking)
        };
        let choice = folder.map(read).transpose()?;
        self.environments.choose(&root, choice.as_ref()).map_err(system)?;
        let own = self.servers.keys().map(|(key, _)| key).filter(|(_, own)| own.starts_with(&root));
        for key in own.cloned().collect::<BTreeSet<_>>() {
            self.restart_all(&key);
        }
        self.environments(file)
    }

    /// Sends a request to the first language server of a file that has the feature. Without a
    /// server, `later` is dropped, which sends an error.
    pub fn ask(&self, id: FileId, question: Question, later: Later) {
        let own = self.files.get(&id).and_then(|file| self.plugin(file));
        let Some((plugin, key)) = own else { return };
        let is_able = |(index, server): &(usize, &ServerProgram)| {
            let is_own = !matches!(&question, Question::Act(action) if action.server != *index);
            is_own && server.features.contains(&question.feature())
        };
        let able = plugin.servers.iter().enumerate().filter(is_able);
        let mut servers = able.filter_map(|(index, _)| self.servers.get(&(key.clone(), index)));
        if let Question::Actions(range) = &question {
            ask_for_actions(servers, id, range, later);
        } else if let Some(server) = servers.next() {
            server.send(server::Job::Ask(id, question, later));
        }
    }

    /// Returns the plugin of a file with the key of its language servers.
    fn plugin<'a>(&'a self, file: &'a File) -> Option<(&'a Plugin, &'a Key)> {
        file.key.as_ref().map(|key| (&self.all[&key.0], key))
    }

    /// Returns an error unless the user has allowed the plugin of a file to run a program, and trusts
    /// the project of the file.
    fn check(&self, file: &File, program: &str) -> Result<(), Problem> {
        let (plugin, key) = self.plugin(file).ok_or(Problem::UnknownPlugin)?;
        if !self.allowed.has(&plugin.holder, program) {
            let (plugin, name) = (plugin.id.clone(), plugin.name.clone());
            return Err(Problem::NotAllowed { plugin, name, programs: vec![program.to_owned()] });
        }
        // The servers of a library file can belong to another project.
        self.check_trust(&(plugin.id.clone(), root(&file.path, plugin.roots())), program)?;
        self.check_trust(key, program)
    }

    /// Returns the project that the user must trust for a root folder.
    fn project(&self, (plugin, root): &Key) -> Project {
        project(root, self.all[plugin].roots())
    }

    fn check_trust(&self, key: &Key, program: &str) -> Result<(), Problem> {
        self.check_project(self.project(key), program)
    }

    fn check_project(&self, project: Project, program: &str) -> Result<(), Problem> {
        if self.trusted.covers(&project) {
            return Ok(());
        }
        Err(Problem::NotTrusted { project, program: program.to_owned() })
    }

    /// Replies with the command that runs the test at a position, or all tests in the folder.
    pub fn test(&self, id: FileId, at: Option<usize>, later: Later) {
        let tested = self.files.get(&id).and_then(|file| {
            let (plugin, key) = self.plugin(file)?;
            Some((file, key, plugin.tests.clone()?))
        });
        let Some((file, key, tests)) = tested else {
            let none = "No plugin defines a test command for this file";
            return later.answer(Err(Problem::System(none.into())));
        };
        if let Err(problem) = self.check(file, &tests.program) {
            return later.answer(Err(problem));
        }
        let program = Environment::resolve(self.environment(key).as_ref(), &tests.program);
        let program = program.display().to_string();
        let command =
            |words: Vec<String>| Answer::Command(std::iter::once(program).chain(words).collect());
        let Some(position) = at else { return later.answer(Ok(command(tests.all))) };
        let later = later.or(Problem::System("The highlighter ended unexpectedly".into()));
        let name = file.path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let found = Box::new(move |names: Result<&[&str], String>| {
            later.answer(names.map_err(Problem::System).map(|names| {
                let test = match &tests.separator {
                    Some(separator) => names.join(separator),
                    None => names.last().copied().unwrap_or_default().to_owned(),
                };
                let put = |word: &String| word.replace("{file}", &name).replace("{name}", &test);
                command(tests.one.iter().map(put).collect())
            }));
        });
        self.paint(id, painter::Job::Test(id, position, found));
    }

    /// Highlights code in the language of a file. Without a grammar for it, the answer is empty.
    pub fn color_code(&mut self, path: &Path, code: Vec<String>, later: Later) {
        let grammar = |plugin: String| Some((self.all[&plugin].grammar(path)?, plugin));
        let Some((index, plugin)) = self.owner(path).and_then(grammar) else {
            return later.answer(Ok(Answer::Colors(Vec::new())));
        };
        let later = later.or(Problem::System("The highlighter ended unexpectedly".into()));
        let tell = Box::new(|colors| later.answer(Ok(Answer::Colors(colors))));
        self.painter((plugin, index)).send(painter::Job::Color(code, tell));
    }

    fn open(&mut self, id: FileId, path: PathBuf, text: &str) {
        self.files.insert(id, File { path, text: Text::from(text), edits: 0, key: None });
        self.join(id);
    }

    /// Returns the ID of the plugin that supports a file.
    fn owner(&self, path: &Path) -> Option<String> {
        let mut plugins = self.all.values();
        let named = plugins.clone().find(|plugin| plugin.takes_name(path));
        let plugin = named.or_else(|| plugins.find(|plugin| plugin.takes(path)));
        plugin.map(|plugin| plugin.id.clone())
    }

    /// Assigns a file to the plugin that supports it.
    fn join(&mut self, id: FileId) {
        let Some(path) = self.files.get(&id).map(|file| file.path.clone()) else { return };
        let Some(plugin) = self.owner(&path) else { return };
        let root = self.home(&plugin, &path, root(&path, self.all[&plugin].roots()));
        if let Some(file) = self.files.get_mut(&id) {
            file.key = Some((plugin, root));
        }
        self.tell_language(id);
        self.color(id);
        self.share(id);
        self.ask_first(id);
        self.serve(id);
    }

    fn tell_language(&self, id: FileId) {
        let own = self.files.get(&id).and_then(|file| Some((self.plugin(file)?.0, &file.path)));
        let language = own.map(|(plugin, path)| plugin.language(path).clone());
        (self.tell)(Event::Language { file: id, language });
    }

    /// Reports each language server of a file to the window, or the reason why it is off.
    fn tell_services(&self, id: FileId) {
        let own = self.files.get(&id).and_then(|file| self.plugin(file));
        let Some((plugin, project)) = own else { return };
        for (index, server) in plugin.servers.iter().enumerate() {
            let key = (project.clone(), index);
            let service = if let Some(server) = self.servers.get(&key) {
                Service::Server(server.start.id)
            } else if !self.is_allowed(&key) {
                Service::NotAllowed
            } else if self.obstacle(project).is_some() {
                Service::NotTrusted
            } else {
                Service::Off
            };
            let program = server.program.clone();
            (self.tell)(Event::Service { file: id, index, program, service });
        }
    }

    /// Asks the user whether the language servers of a file may run, unless their programs are
    /// already allowed. The window discards the question of an old plugin version, so a new version
    /// asks again.
    fn ask_first(&self, id: FileId) {
        let own = self.files.get(&id).and_then(|file| self.plugin(file));
        let Some((Plugin { id: plugin, name, holder, servers, .. }, _)) = own else { return };
        let mut programs: Vec<_> = servers.iter().map(ServerProgram::line).collect();
        programs.retain(|program| !self.allowed.has(holder, program));
        if !programs.is_empty() {
            let (plugin, name) = (plugin.clone(), name.clone());
            (self.tell)(Event::Asks { plugin, name, programs });
        }
    }

    /// Removes a file from its plugin, which had this number of language servers. Clears the
    /// highlights, diagnostics and language of the file in the window.
    fn leave(&mut self, id: FileId, servers: usize) {
        self.paint(id, painter::Job::Close(id));
        self.tell_servers(|| server::Job::Close(id));
        if let Some(file) = self.files.get_mut(&id)
            && file.key.take().is_some()
        {
            let edits = file.edits;
            self.clear_faults(id, edits, servers);
            self.tell_language(id);
        }
    }

    /// Clears the diagnostics of a file from this number of language servers.
    fn clear_faults(&self, file: FileId, edits: u64, servers: usize) {
        for index in 0..servers {
            (self.tell)(Event::Faults { file, index, edits, faults: Vec::new() });
        }
    }

    /// Returns the plugin and the index of the grammar for a file, if there is one.
    fn brush(&self, id: FileId) -> Option<(String, usize)> {
        let file = self.files.get(&id)?;
        let (plugin, _) = file.key.as_ref()?;
        Some((plugin.clone(), self.all.get(plugin)?.grammar(&file.path)?))
    }

    /// Starts the highlighting of a file, if its plugin has a grammar for it.
    fn color(&mut self, id: FileId) {
        let Some(key) = self.brush(id) else { return };
        let Some(file) = self.files.get(&id) else { return };
        let job = painter::Job::Open(id, file.text.clone(), file.edits);
        self.painter(key).send(job);
    }

    /// Returns the highlighter for a grammar, and starts it first if necessary.
    fn painter(&mut self, key: (String, usize)) -> &Painter {
        let grammar = &self.all[&key.0].grammars[key.1];
        let start = || Painter::start(Arc::clone(grammar), Arc::clone(&self.tell));
        self.painters.entry(key).or_insert_with(start)
    }

    /// Returns the project root of the servers for a file. If no server runs in `own`, but another
    /// one has returned a position in this file, it returns the root of that server, because a
    /// library does not need its own server.
    fn home(&mut self, plugin: &str, path: &Path, own: PathBuf) -> PathBuf {
        if self.runs(&(plugin.to_owned(), own.clone())) {
            return own;
        }
        let mut servers = self.servers.iter_mut().filter(|(((id, _), _), _)| id == plugin);
        let found =
            servers.find_map(|(((_, root), _), server)| server.has_found(path).then_some(root));
        found.cloned().unwrap_or(own)
    }

    /// Whether one of the servers of a project runs.
    fn runs(&self, project: &Key) -> bool {
        self.servers.keys().any(|(key, _)| key == project)
    }

    /// Stops the servers without open files, except those of one project. The user can return to the
    /// last project, and a server takes a long time to start.
    fn end_unused(&mut self, except: &Key) {
        let files = &self.files;
        let is_used = |key: &_| files.values().any(|file| file.key.as_ref() == Some(key));
        self.servers.retain(|(key, _), _| key == except || is_used(key));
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

    /// Sends a file to all running servers.
    fn share(&self, id: FileId) {
        let Some(file) = self.files.get(&id) else { return };
        for ((project, _), server) in &self.servers {
            file.open(id, project).into_iter().for_each(|job| server.send(job));
        }
    }

    /// Returns the open files of the projects that pass the filter.
    fn files_of(&self, is_concerned: impl Fn(&Key) -> bool) -> Vec<FileId> {
        let files = self.files.iter();
        let files = files.filter(|(_, file)| file.key.as_ref().is_some_and(&is_concerned));
        files.map(|(id, _)| *id).collect()
    }

    /// Starts the missing servers of a file if the user trusts its project, and reports all of them
    /// to the window.
    fn serve(&mut self, id: FileId) {
        let Some(key) = self.files.get(&id).and_then(|file| file.key.clone()) else { return };
        let lacking = self.lacking(&key);
        let obstacle = if lacking.is_empty() { None } else { self.obstacle(&key) };
        if let Some(event) = obstacle {
            (self.tell)(event);
        } else {
            for index in lacking {
                self.start((key.clone(), index));
            }
            if self.runs(&key) {
                self.end_unused(&key);
            }
        }
        self.tell_services(id);
    }

    /// Starts a language server, which receives all open files.
    fn start(&mut self, key: ServerKey) {
        let ((plugin, root), index) = &key;
        self.last.0 += 1;
        let server = self.all[plugin].servers[*index].clone();
        let environment = self.environment(&key.0);
        let program = Environment::resolve(environment.as_ref(), &server.program);
        let (id, index, root) = (self.last, *index, root.clone());
        let start = Start { id, index, server, program, root, environment };
        let new = Server::start(start, Arc::clone(&self.tell));
        let jobs = self.files.iter().filter_map(|(id, file)| file.open(*id, &key.0));
        jobs.for_each(|job| new.send(job));
        self.servers.insert(key, new);
    }

    /// Stops the servers of the projects that pass the filter, and discards their last events.
    fn end_servers(&mut self, is_concerned: impl Fn(&Key) -> bool) {
        self.restarts.retain(|(project, _), _| !is_concerned(project));
        self.servers.retain(|(project, _), server| {
            let stays = !is_concerned(project);
            if !stays {
                server.silence();
            }
            stays
        });
    }

    /// Restarts all servers of a project and clears their diagnostics.
    fn restart_all(&mut self, project: &Key) {
        self.end_servers(|own| own == project);
        let count = self.all[&project.0].servers.len();
        let own = self.files.iter().filter(|(_, file)| file.key.as_ref() == Some(project));
        own.for_each(|(id, file)| self.clear_faults(*id, file.edits, count));
        for file in self.files_of(|key| key == project) {
            self.serve(file);
        }
    }

    /// Restarts the language servers of a file that have ended unexpectedly, with all of their files.
    fn restart(&mut self, id: FileId) {
        let Some(project) = self.files.get(&id).and_then(|file| file.key.clone()) else { return };
        for index in 0..self.all[&project.0].servers.len() {
            let key = (project.clone(), index);
            if self.servers.get(&key).is_some_and(Server::has_ended) {
                self.restart_one(key);
            }
        }
    }

    /// Restarts a language server. After [`Restarts::MOST`] restarts in a short time, it stays off.
    fn restart_one(&mut self, key: ServerKey) {
        let ((plugin, _), index) = &key;
        let program = &self.all[plugin].servers[*index].program;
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
        let project = key.0.clone();
        self.start(key);
        let own = self.files.iter().filter(|(_, file)| file.key.as_ref() == Some(&project));
        own.for_each(|(id, _)| self.tell_services(*id));
    }

    fn paint(&self, id: FileId, job: painter::Job) {
        if let Some(painter) = self.brush(id).and_then(|key| self.painters.get(&key)) {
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
/// An earlier name takes precedence over a nearer folder. The home folder is only the root of the
/// files directly in it, because a yes for one of them would otherwise include every download.
fn root(path: &Path, names: &[String]) -> PathBuf {
    root_of(path.parent().unwrap_or(path), names)
}

/// Returns the root of the files in a folder.
fn root_of(folder: &Path, names: &[String]) -> PathBuf {
    let nearest = |name: &String| {
        let found = folder.ancestors().find(|folder| folder.join(name).exists());
        found.filter(|folder| !has_home(folder))
    };
    names.iter().find_map(nearest).unwrap_or(folder).to_owned()
}

#[cfg(test)]
mod tests {
    use std::fs;

    #[cfg(unix)]
    use text_editor_plugin::Feature;
    #[cfg(unix)]
    use text_editor_protocol::{FromHost, Passage, ServerState, Spot};

    use super::*;
    #[cfg(unix)]
    use crate::console::tests::python;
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

    #[test]
    fn a_build_file_in_the_home_folder_is_only_for_the_files_next_to_it() {
        let home = dunce::canonicalize(std::env::home_dir().unwrap()).unwrap();
        // The folder above the home folder contains this name.
        let names = [home.file_name().unwrap().to_str().unwrap().to_owned()];
        let clone = home.join("downloads-of-a-test/clone");
        assert_eq!(root(&clone.join("a.py"), &names), clone);
        assert_eq!(root(&home.join("a.py"), &names), home);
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
            rust.grammars.clear();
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
        old.grammars.clear();
        let mut new = old.clone();
        old.servers[0].program = program.to_str().unwrap().into();
        new.servers[0].program = "other".into();
        plugins.replace("rust", Some(old));
        plugins.allow("rust", &[program.to_str().unwrap().into()]).unwrap();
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
                Event::Service { file, program: own, service, .. } => {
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
        other.grammars.clear();
        other.servers[0].program.clone_from(&program);
        other.servers[0].language = "other".into();
        projects.plugins.replace("rust", Some(other));
        let new = [(0, Service::Server(ServerId(3))), (1, Service::Server(ServerId(4)))];
        assert_eq!(services(), new);
        let mut other = rust();
        other.grammars.clear();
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
        wait(&Event::Service { file: FileId(3), index: 0, program, service: Service::Off });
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

    /// A plugin with two servers in a trusted project. Only the first one describes names, and only
    /// the second one formats. The diagnostic of each server contains the number of opened files. Each
    /// start adds a line to a log, with the environment and the first folder of `PATH`.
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
echo "$1 $VIRTUAL_ENV ${{PATH%%:*}}" >> "$0.log"
range='"range":{{"start":{place},"end":{place}}}'
opened=0
while read -r _ length; do
    read -r _
    body=$(dd bs=1 count="${{length%?}}" 2>/dev/null)
    id=${{body#*:}} id=${{id%%,*}} uri=${{body#*'"uri":"'}} uri=${{uri%%\"*}}
    case $body in
    *'"initialize"'*) say '{{"id":0,"result":{{"capabilities":{{}}}}}}' ;;
    *'/hover"'*) say '{{"id":'$id',"result":{{"contents":"'$1'"}}}}' ;;
    *'/codeAction"'*)
        edit='"edit":{{"changes":{{"'$uri'":[{{'$range',"newText":"'$1'"}}]}}}}'
        say '{{"id":'$id',"result":[{{"title":"'$1'",'$edit'}},{{"title":"fix of '$1'","kind":"quickfix",'$edit'}}]}}' ;;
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
            rust.grammars.clear();
            let mut types = rust.servers.remove(0);
            types.program = program.to_str().unwrap().into();
            types.arguments = vec!["types".into()];
            let mut rules = types.clone();
            rules.arguments = vec!["rules".into()];
            types.features.retain(|feature| *feature != Feature::Format);
            rules.features.retain(|feature| *feature != Feature::Hover);
            rust.servers = vec![types, rules];
            rust.runner = Some(python());
            let programs = [&rust.servers[0], &rust.servers[1]].map(ServerProgram::line);
            plugins.replace("rust", Some(rust));
            let here = path(&folder, ".").to_str().unwrap().to_owned();
            plugins.trust(&Project { folder: here, has_subfolders: true }).unwrap();
            Self { folder, plugins, told, programs }
        }

        fn open(&mut self, file: u32, name: &str) {
            let path = path(&self.folder, ".").join(name);
            self.plugins.open(FileId(file), path, "a");
        }

        fn allow(&mut self, programs: &[usize]) {
            let programs: Vec<_> = programs.iter().map(|&at| self.programs[at].clone()).collect();
            self.plugins.allow("rust", &programs).unwrap();
        }

        /// Returns the next diagnostics by server and file.
        fn faults(&self, count: usize) -> Vec<(usize, u32, String)> {
            let faults = std::iter::from_fn(|| {
                let long = Duration::from_secs(20);
                Some(self.told.recv_timeout(long).unwrap())
            });
            let faults = faults.filter_map(|event| match event {
                Event::Faults { file, index, faults, .. } => {
                    let texts: Vec<_> = faults.into_iter().map(|fault| fault.message).collect();
                    Some((index, file.0, texts.concat()))
                }
                _ => None,
            });
            let mut faults: Vec<_> = faults.take(count).collect();
            faults.sort();
            faults
        }

        /// Returns the last start of each server.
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
    fn fault(index: usize, file: u32, text: &str) -> (usize, u32, String) {
        (index, file, text.to_owned())
    }

    #[cfg(unix)]
    #[test]
    fn each_server_answers_the_requests_for_its_features() {
        let mut pair = Pair::new();
        pair.open(0, "a.rs");
        let asks: Vec<_> = pair.told.try_iter().collect();
        let (plugin, name) = ("rust".into(), "Rust".into());
        let programs = pair.programs.to_vec();
        assert!(asks.contains(&Event::Asks { plugin, name, programs }), "{asks:?}");
        pair.allow(&[0, 1]);
        assert_eq!(pair.faults(2), [fault(0, 0, "types 1"), fault(1, 0, "rules 1")]);
        let title = "types".to_owned();
        let text = vec![Passage { text: title.clone(), ..Passage::default() }];
        let description = Ok(Answer::Description { title, text });
        assert_eq!(pair.ask(Question::Describe(0)), description);
        let change = Change::new(vec![text_editor_text::Edit::new(0..0, "rules")]).unwrap();
        assert_eq!(pair.ask(Question::Format), Ok(Answer::Change(change)));
        pair.plugins.replace("rust", None);
        assert_eq!(pair.faults(2), [fault(0, 0, ""), fault(1, 0, "")]);
    }

    #[cfg(unix)]
    #[test]
    fn the_actions_of_each_server_are_in_one_list() {
        let mut pair = Pair::new();
        pair.open(0, "a.rs");
        pair.allow(&[0, 1]);
        pair.faults(2);
        let Ok(Answer::Actions(actions)) = pair.ask(Question::Actions(0..0)) else {
            panic!("no actions")
        };
        let titles: Vec<_> = actions.iter().map(|action| action.title.as_str()).collect();
        // The fixes come first, and the servers have the order of the manifest.
        assert_eq!(titles, ["fix of types", "fix of rules", "types", "rules"]);
        for (action, text) in actions.iter().zip(["types", "rules"]) {
            let Ok(Answer::Changes(changes)) = pair.ask(Question::Act(action.id)) else {
                panic!("no changes")
            };
            assert_eq!(changes[0].change.edits()[0].text, text);
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_server_that_is_allowed_later_does_not_restart_the_other() {
        let mut pair = Pair::new();
        pair.open(0, "a.rs");
        pair.allow(&[1]);
        assert_eq!(pair.faults(1), [fault(1, 0, "rules 1")]);
        assert_eq!(pair.ask(Question::Describe(0)), Err(Problem::NoServer));
        pair.told.try_iter().for_each(drop);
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
    fn servers_restart_for_a_new_environment() {
        let mut pair = Pair::new();
        pair.open(0, "a.rs");
        pair.allow(&[0, 1]);
        pair.faults(2);
        pair.plugins.look();
        assert_eq!(pair.told.try_iter().filter(is_fault).count(), 0);
        let folder = path(&pair.folder, ".").join(".venv");
        make(&folder, true);
        for _ in 0..2 {
            pair.plugins.look();
        }
        let again =
            [fault(0, 0, ""), fault(0, 0, "types 1"), fault(1, 0, ""), fault(1, 0, "rules 1")];
        assert_eq!(pair.faults(4), again);
        assert_eq!(pair.told.try_iter().filter(is_fault).count(), 0);
        assert_eq!(pair.starts(), starts(&folder));
    }

    #[cfg(unix)]
    const fn is_fault(event: &Event) -> bool {
        matches!(event, Event::Faults { .. })
    }

    #[cfg(unix)]
    fn starts(folder: &Path) -> [String; 2] {
        let folder = folder.display();
        ["rules", "types"].map(|server| format!("{server} {folder} {folder}/bin"))
    }

    #[cfg(unix)]
    #[test]
    fn servers_restart_after_each_selection() {
        let mut pair = Pair::new();
        pair.open(0, "a.rs");
        pair.allow(&[0, 1]);
        pair.faults(2);
        let folder = path(&pair.folder, ".").join("other");
        make(&folder, true);
        for _ in 0..2 {
            let answer = pair.plugins.use_environment(FileId(0), Some("other/"));
            let folders = vec!["other".to_owned()];
            assert_eq!(answer, Ok(Answer::Environments { folders, is_chosen: true }));
            pair.faults(4);
            assert_eq!(pair.starts(), starts(&folder));
        }
        pair.plugins.look();
        assert_eq!(pair.told.try_iter().filter(is_fault).count(), 0);
        fs::remove_file(folder.join("pyvenv.cfg")).unwrap();
        pair.plugins.look();
        assert_eq!(pair.faults(4).len(), 4);
    }

    #[cfg(unix)]
    #[test]
    fn a_plugin_without_an_interpreter_has_the_environment_too() {
        let mut pair = Pair::new();
        let mut rust = pair.plugins.all["rust"].clone();
        rust.runner = None;
        pair.plugins.replace("rust", Some(rust));
        let folder = path(&pair.folder, ".").join(".pixi/envs/default");
        make(&folder, false);
        fs::remove_file(folder.join("bin/python")).unwrap();
        fs::write(path(&pair.folder, ".").join("pixi.toml"), "").unwrap();
        pair.open(0, "a.rs");
        pair.allow(&[0, 1]);
        pair.faults(2);
        let started = |pair: &Pair| {
            pair.plugins
                .servers
                .values()
                .map(|server| server.start.environment.clone())
                .collect::<Vec<_>>()
        };
        let own = Environment::read(&folder);
        assert!(own.is_some());
        assert_eq!(started(&pair), [own.clone(), own]);
        // Without its interpreter, a plugin does not use the environment before the user selects it.
        let mut rust = pair.plugins.all["rust"].clone();
        rust.runner = Some(python());
        pair.plugins.replace("rust", Some(rust));
        pair.plugins.look();
        assert_eq!(started(&pair), [None, None]);
        let chosen = folder.to_str().unwrap();
        pair.plugins.use_environment(FileId(0), Some(chosen)).unwrap();
        assert_eq!(started(&pair), [Environment::read(&folder), Environment::read(&folder)]);
    }

    #[test]
    fn a_terminal_has_the_environment_only_in_a_trusted_project() {
        let folder = tempfile::tempdir().unwrap();
        let project = dunce::canonicalize(folder.path()).unwrap().join("project");
        let own = make(&project.join(".venv"), true);
        let mut plugins = Plugins::new(&folder.path().join("data"), |_| ());
        plugins.open(FileId(0), project.join("a.txt"), "");
        assert_eq!(plugins.environment_for_terminal(FileId(0)), None);
        let folder = project.to_str().unwrap().to_owned();
        plugins.trust(&Project { folder, has_subfolders: true }).unwrap();
        assert_eq!(plugins.environment_for_terminal(FileId(0)), Some(own));
    }

    #[cfg(unix)]
    #[test]
    fn a_server_in_the_environment_takes_precedence_over_path() {
        let mut pair = Pair::new();
        let server = pair.folder.path().join("server");
        let mut rust = pair.plugins.all["rust"].clone();
        rust.servers[0].program = "server-in-no-path".into();
        rust.servers.truncate(1);
        pair.programs[0] = rust.servers[0].line();
        pair.plugins.replace("rust", Some(rust));
        let folder = path(&pair.folder, ".").join(".venv");
        make(&folder, true);
        pair.open(0, "a.rs");
        pair.allow(&[0]);
        let program =
            |pair: &Pair| pair.plugins.servers.values().next().unwrap().start.program.clone();
        assert_eq!(program(&pair), Path::new("server-in-no-path"));
        let own = folder.join("bin/server-in-no-path");
        // Another process writes the file. A program that a second test starts at this moment would keep
        // it open, and Linux does not start a program that is open for writing.
        assert!(std::process::Command::new("cp").args([&server, &own]).status().unwrap().success());
        pair.plugins.look();
        assert_eq!(program(&pair), own);
        let types = fault(0, 0, "types 1");
        assert!(std::iter::from_fn(|| pair.faults(1).pop()).any(|fault| fault == types));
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
