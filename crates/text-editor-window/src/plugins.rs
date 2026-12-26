use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::{env, fs, thread};

use text_editor_plugin::{
    CodeCommand, CodeFile, LineButton, Manifest, ModeLineFile, Package, Right, ThemeFile, Version,
    pack_code, sha256,
};
use text_editor_protocol::PluginVersion;

use crate::catalog::{self, name};
use crate::editor::KeyTable;
use crate::releases::{Newest, Release, Source, Visit};
use crate::settings::{LookPart, Settings};
use crate::shelf::Shelf;

/// A job for the plugin threads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PluginJob {
    Download(Download),
    /// Restores the version before the one that is active in this window.
    Restore(PluginVersion),
    /// Removes the package from a file, or else the installed plugin with its older versions.
    Remove(PluginVersion),
    /// Loads a plugin from a package or a WebAssembly file, until the editor closes.
    Load(String),
    /// Reads a package for the host.
    Read(PluginVersion),
    /// Reads the manifests and the themes of the active plugins.
    Contents,
    /// Saves the ID of the selected theme, or `None` for the look without a theme.
    KeepTheme(Option<String>),
    /// Saves the ID of the selected mode line, or `None` for the one of Emacs.
    KeepModeLine(Option<String>),
    /// Saves the ID of the selected key table, or `None` for the usual keys.
    KeepKeys(Option<String>),
}

/// A file of an active plugin that describes a part of the window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginFile<T> {
    /// The ID of its plugin. A mode line also has its own name, such as `ID/status-bar`.
    pub id: String,
    /// The name or the description for a prompt.
    pub name: String,
    pub file: T,
}

pub type Theme = PluginFile<ThemeFile>;
pub type ModeLinePlugin = PluginFile<Arc<ModeLineFile>>;

impl Theme {
    fn read(package: &Package) -> Result<Vec<Self>, String> {
        let Manifest { id, name, .. } = &package.manifest;
        let own = |file| Self { id: id.clone(), name: name.clone(), file };
        Ok(package.theme()?.map(own).into_iter().collect())
    }
}

impl ModeLinePlugin {
    fn read(package: &Package) -> Result<Vec<Self>, String> {
        let own = |(name, file): (String, ModeLineFile)| Self {
            id: format!("{}/{name}", package.manifest.id),
            name: file.about.clone(),
            file: Arc::new(file),
        };
        Ok(package.mode_lines()?.into_iter().map(own).collect())
    }
}

/// Returns the ID of the plugin in the ID of a file, such as `a` for `a/status-bar`.
fn plugin_of(id: &str) -> &str {
    id.split_once('/').map_or(id, |(plugin, _)| plugin)
}

/// The commands and the rights of an active plugin with code.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Code {
    /// The ID of the plugin.
    pub id: String,
    pub name: String,
    pub rights: Vec<Right>,
    /// The extensions of the open files that the code can read.
    pub files: Vec<String>,
    /// Whether the code can also change these files.
    pub edits: bool,
    pub commands: Vec<CodeCommand>,
    pub buttons: Vec<LineButton>,
}

impl Code {
    /// Returns the code of a manifest, or `None` if the plugin does not have any.
    pub fn new(manifest: &Manifest) -> Option<Self> {
        let CodeFile { rights, files, edits, .. } = manifest.code.clone()?;
        Some(Self {
            id: manifest.id.clone(),
            name: manifest.name.clone(),
            rights,
            files,
            edits,
            commands: manifest.commands.clone(),
            buttons: manifest.buttons.clone(),
        })
    }
}

/// The parts of the active plugins that the window uses itself.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Contents {
    pub themes: Vec<Theme>,
    pub keys: Vec<KeyTable>,
    pub code: Vec<Code>,
    pub manifests: Vec<Manifest>,
    pub mode_lines: Vec<ModeLinePlugin>,
}

/// A job that connects to GitHub.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Download {
    /// Installs the newest compatible release.
    Install {
        id: String,
    },
    /// Checks for newer releases of the active plugins, or for the newest release of each plugin.
    Look {
        all: bool,
    },
    Update(Release),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PluginNews {
    /// The plugins that are active from now on.
    Active {
        plugins: Vec<PluginVersion>,
        contents: Contents,
        message: String,
    },
    Contents(Contents),
    /// A package for the host.
    Package(Vec<u8>),
    /// The newer releases, each with the active version that it can replace. `plugins` contains
    /// the active versions, because another window may have changed them.
    Newer {
        plugins: Vec<PluginVersion>,
        releases: Vec<(Release, String)>,
        message: String,
    },
    /// The newest release of each plugin by ID, or the reason why it is unknown.
    Newest(Vec<(String, Result<Newest, String>)>),
    Failed(String),
}

/// A plugin from a file, which is active for one session.
struct Guest {
    plugin: PluginVersion,
    bytes: Vec<u8>,
}

impl Guest {
    /// Reads a package, or a WebAssembly file with its `plugin.toml`.
    fn read(file: &Path) -> Result<(Self, Package), String> {
        let is_code = file.extension().is_some_and(|extension| extension == "wasm");
        let (package, bytes) = if is_code {
            pack_code(file)?
        } else {
            let bytes = fs::read(file).map_err(|error| error.to_string())?;
            (Package::read(&bytes)?, bytes)
        };
        let (id, version) = (package.manifest.id.clone(), package.manifest.version.to_string());
        let file = Some(file.display().to_string());
        Ok((
            Self { plugin: PluginVersion { id, version, sha256: sha256(&bytes), file }, bytes },
            package,
        ))
    }
}

/// Returns the end of a message about a plugin that the user has to select.
const fn how_to_select(manifest: &Manifest) -> &'static str {
    match manifest {
        Manifest { theme: Some(_), .. } => ". Run select-theme to use it",
        Manifest { mode_lines, .. } if !mode_lines.is_empty() => ". Run select-mode-line to use it",
        Manifest { keys: Some(_), .. } => ". Run select-keys to use it",
        _ => "",
    }
}

/// Returns the path that the user means. A `~` at its start is the home folder.
fn full(path: &str) -> PathBuf {
    let rest =
        path.strip_prefix('~').filter(|rest| rest.is_empty() || rest.starts_with(['/', '\\']));
    match (rest, env::home_dir()) {
        (Some(rest), Some(home)) => home.join(rest.trim_start_matches(['/', '\\'])),
        _ => path.into(),
    }
}

/// A task for the thread that manages the stored packages.
enum Task {
    Restore(PluginVersion),
    Remove(PluginVersion),
    Load(String),
    Read(PluginVersion),
    Contents,
    Keep(LookPart, Option<String>),
    Fetched(Result<Fetched, String>),
}

/// The result of a job on the download thread.
enum Fetched {
    /// A downloaded package, and the message for the user after its installation.
    New(Box<Package>, Vec<u8>, String),
    /// The message for the user when there is nothing to install.
    Nothing(String),
    /// The ID and the newest compatible release of each active plugin.
    Newest(Vec<(String, Result<Newest, String>)>),
    /// The same for all plugins.
    All(Vec<(String, Result<Newest, String>)>),
}

/// The installed plugins. One thread manages the stored packages and reports the results, and
/// another one connects to GitHub, so that a slow network does not delay an installed plugin.
#[derive(Debug)]
pub struct Plugins {
    tasks: Sender<Task>,
    downloads: Sender<Download>,
}

/// The active plugins with the selected theme and mode line, for the first frame of the window.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Active {
    pub plugins: Vec<PluginVersion>,
    /// The selected theme.
    pub theme: Option<Theme>,
    /// The selected mode line.
    pub mode_line: Option<ModeLinePlugin>,
    /// The selected key table.
    pub keys: Option<KeyTable>,
}

impl Plugins {
    /// Starts the threads, and returns the active plugins. `file` is a package that replaces the
    /// installed plugin for this session. If it has a theme or a mode line, the session uses that one.
    pub fn start(
        data: &Path,
        settings: Settings,
        file: Option<&Path>,
        tell: impl FnMut(PluginNews) + Send + 'static,
    ) -> (Self, Active) {
        Self::start_with(Source::GITHUB, data, settings, file, tell)
    }

    fn start_with(
        source: Source<'static>,
        data: &Path,
        settings: Settings,
        file: Option<&Path>,
        mut tell: impl FnMut(PluginNews) + Send + 'static,
    ) -> (Self, Active) {
        let guest = file.and_then(|file| {
            let failed = |error| tell(PluginNews::Failed(format!("{}: {error}", file.display())));
            Guest::read(file).map_err(failed).ok()
        });
        let guests = Mutex::new(guest.into_iter().map(|(guest, _)| guest).collect());
        let keeper = Arc::new(Keeper { source, shelf: Shelf::new(data), settings, guests });
        let plugins = keeper.active().unwrap_or_else(|error| {
            tell(PluginNews::Failed(format!("Could not load the installed plugins: {error}")));
            keeper.guests().iter().map(|guest| guest.plugin.clone()).collect()
        });
        let mut fail = |part: LookPart, error: String| {
            tell(PluginNews::Failed(format!("Could not load the {}: {error}", part.name())));
        };
        let theme = keeper.selected(&plugins, LookPart::Theme, Theme::read);
        let theme = theme.map_err(|error| fail(LookPart::Theme, error)).ok().flatten();
        let mode_line = keeper.selected(&plugins, LookPart::ModeLine, ModeLinePlugin::read);
        let mode_line = mode_line.map_err(|error| fail(LookPart::ModeLine, error)).ok().flatten();
        let keys = keeper.selected(&plugins, LookPart::Keys, KeyTable::read);
        let keys = keys.map_err(|error| fail(LookPart::Keys, error)).ok().flatten();
        let (tasks, waiting) = channel();
        let (downloads, wanted) = channel();
        let (own, results) = (Arc::clone(&keeper), tasks.clone());
        thread::spawn(move || {
            for download in wanted {
                let _ = results.send(Task::Fetched(own.fetch(download)));
            }
        });
        let first = plugins.clone();
        thread::spawn(move || {
            // The first frame needs only the theme, the mode line and the keys, and a package with
            // code is large.
            let contents = keeper.contents(&first);
            let has_position = contents.manifests.iter().any(|own| own.position.is_some());
            if has_position || !contents.code.is_empty() {
                tell(PluginNews::Contents(contents));
            }
            for task in waiting {
                tell(keeper.work(task).unwrap_or_else(PluginNews::Failed));
            }
        });
        (Self { tasks, downloads }, Active { plugins, theme, mode_line, keys })
    }

    pub fn send(&self, job: PluginJob) {
        let task = match job {
            PluginJob::Download(download) => {
                let _ = self.downloads.send(download);
                return;
            }
            PluginJob::Restore(plugin) => Task::Restore(plugin),
            PluginJob::Remove(plugin) => Task::Remove(plugin),
            PluginJob::Load(file) => Task::Load(file),
            PluginJob::Read(plugin) => Task::Read(plugin),
            PluginJob::Contents => Task::Contents,
            PluginJob::KeepTheme(id) => Task::Keep(LookPart::Theme, id),
            PluginJob::KeepModeLine(id) => Task::Keep(LookPart::ModeLine, id),
            PluginJob::KeepKeys(id) => Task::Keep(LookPart::Keys, id),
        };
        let _ = self.tasks.send(task);
    }
}

struct Keeper {
    source: Source<'static>,
    shelf: Shelf,
    settings: Settings,
    /// The plugins from files, which take the place of the installed ones with the same IDs.
    guests: Mutex<Vec<Guest>>,
}

impl Keeper {
    fn guests(&self) -> MutexGuard<'_, Vec<Guest>> {
        self.guests.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Returns the theme, the mode line or the keys of a plugin from a file, or else those in the
    /// settings.
    /// Without the name of a mode line, it is the default of its plugin.
    fn selected<T>(
        &self,
        active: &[PluginVersion],
        part: LookPart,
        read: fn(&Package) -> Result<Vec<PluginFile<T>>, String>,
    ) -> Result<Option<PluginFile<T>>, String> {
        for guest in self.guests().iter() {
            if let Some(look) = read(&Package::read(&guest.bytes)?)?.into_iter().next() {
                return Ok(Some(look));
            }
        }
        let Some(id) = self.settings.plugin(part)? else { return Ok(None) };
        let own = plugin_of(&id);
        let plugin = active.iter().find(|plugin| plugin.id == own);
        let plugin = plugin.ok_or_else(|| format!("the {} plugin is not installed", name(own)))?;
        let looks = read(&Package::read(&self.read(plugin)?)?)?;
        let look = looks.into_iter().find(|look| own == id || look.id == id);
        look.map(Some).ok_or_else(|| {
            let wanted = id.split_once('/').map_or("", |(_, name)| name);
            format!("the {} plugin lacks a {} {wanted}", name(own), part.name()).trim_end().into()
        })
    }

    /// Returns the manifests and the files for the window of the active plugins. A package that
    /// cannot be read is left out, because the host reports it.
    fn contents(&self, active: &[PluginVersion]) -> Contents {
        let mut contents = Contents::default();
        for plugin in active {
            let Ok(package) = self.read(plugin).and_then(|bytes| Package::read(&bytes)) else {
                continue;
            };
            contents.themes.extend(Theme::read(&package).unwrap_or_default());
            contents.mode_lines.extend(ModeLinePlugin::read(&package).unwrap_or_default());
            contents.keys.extend(KeyTable::read(&package).unwrap_or_default());
            contents.code.extend(Code::new(&package.manifest));
            contents.manifests.push(package.manifest);
        }
        contents
    }

    fn active(&self) -> Result<Vec<PluginVersion>, String> {
        let mut active = self.shelf.active()?;
        for guest in self.guests().iter() {
            active.retain(|plugin| plugin.id != guest.plugin.id);
            active.push(guest.plugin.clone());
        }
        Ok(active)
    }

    fn fetch(&self, download: Download) -> Result<Fetched, String> {
        match download {
            Download::Install { id } => self.install(&id).map_err(|error| {
                let active = self.active();
                let is_missing =
                    active.is_ok_and(|active| active.iter().all(|plugin| plugin.id != id));
                let state = if is_missing { ". Files still open as plain text" } else { "" };
                format!("Could not install the {} plugin: {error}{state}", name(&id))
            }),
            Download::Look { all } => self
                .look(all)
                .map_err(|error| format!("Could not check for new plugin versions: {error}")),
            Download::Update(release) => self.update(&release).map_err(|error| {
                format!("Could not update the {} plugin: {error}", name(&release.id))
            }),
        }
    }

    fn work(&self, task: Task) -> Result<PluginNews, String> {
        match task {
            Task::Restore(plugin) => {
                let id = &plugin.id;
                let failed = |error| format!("Could not restore the {} plugin: {error}", name(id));
                let version = self.not_guest(id).and_then(|()| self.shelf.go_back(&plugin));
                let version = version.map_err(failed)?;
                self.tell_active(format!("Restored the {} plugin to {version}", name(id)))
            }
            Task::Remove(plugin) => {
                let failed =
                    |error| format!("Could not remove the {} plugin: {error}", name(&plugin.id));
                let message = self.remove(&plugin).map_err(failed)?;
                self.tell_active(message)
            }
            Task::Load(file) => {
                let message =
                    self.load(&file).map_err(|error| format!("Could not load {file}: {error}"))?;
                self.tell_active(message)
            }
            Task::Read(plugin) => self.read(&plugin).map(PluginNews::Package),
            Task::Contents => Ok(PluginNews::Contents(self.contents(&self.active()?))),
            Task::Keep(part, id) => {
                let kept = self.settings.set_plugin(part, id.as_deref());
                kept.map_err(|error| format!("Could not save the {}: {error}", part.name()))?;
                Ok(PluginNews::Contents(self.contents(&self.active()?)))
            }
            Task::Fetched(fetched) => match fetched? {
                Fetched::New(package, bytes, message) => {
                    let failed = |error| {
                        format!(
                            "Could not install the {} plugin: {error}",
                            name(&package.manifest.id)
                        )
                    };
                    KeyTable::read(&package).map_err(failed)?;
                    self.shelf.add(&package, &bytes).map_err(failed)?;
                    self.tell_active(message)
                }
                Fetched::Nothing(message) => self.tell_active(message),
                Fetched::Newest(found) => self.compare(found),
                Fetched::All(found) => Ok(PluginNews::Newest(found)),
            },
        }
    }

    fn tell_active(&self, message: String) -> Result<PluginNews, String> {
        let plugins = self.active()?;
        Ok(PluginNews::Active { contents: self.contents(&plugins), plugins, message })
    }

    fn not_guest(&self, id: &str) -> Result<(), String> {
        if self.guests().iter().any(|guest| guest.plugin.id == id) {
            return Err("it is loaded from a file".into());
        }
        Ok(())
    }

    /// Loads a plugin from a file, in place of the one with the same ID. Returns the message for the
    /// user.
    fn load(&self, file: &str) -> Result<String, String> {
        let (guest, package) = Guest::read(&full(file))?;
        KeyTable::read(&package)?;
        let Manifest { id, name, version, commands, .. } = &package.manifest;
        let mut guests = self.guests();
        guests.retain(|other| other.plugin.id != *id);
        guests.push(guest);
        let start = commands.iter().find(|command| command.views.is_empty());
        let next = match start {
            Some(command) => format!(". Run {} to start it", command.name),
            None => how_to_select(&package.manifest).into(),
        };
        Ok(format!("The {name} plugin {version} is loaded until the editor closes{next}"))
    }

    /// Removes a plugin, and returns the message for the user.
    fn remove(&self, plugin: &PluginVersion) -> Result<String, String> {
        let (id, name) = (&plugin.id, name(&plugin.id));
        if plugin.file.is_some() {
            self.guests().retain(|guest| guest.plugin.id != *id);
            let installed = self.shelf.active()?.into_iter().find(|other| other.id == *id);
            let installed = installed
                .map_or_default(|own| format!(". The installed version {} is active", own.version));
            return Ok(format!("The {name} plugin from the file is removed{installed}"));
        }
        self.not_guest(id)?;
        self.shelf.remove(id)?;
        // At the next start, the theme, the mode line or the keys would be missing.
        for part in LookPart::ALL {
            let selected = self.settings.plugin(part).ok().flatten();
            if selected.is_some_and(|own| plugin_of(&own) == id) {
                self.settings.set_plugin(part, None)?;
            }
        }
        Ok(format!("The {name} plugin is removed"))
    }

    fn install(&self, id: &str) -> Result<Fetched, String> {
        self.not_guest(id)?;
        let mut visit = Visit::new(self.source);
        visit.list()?;
        let newest = visit.newest(id)?;
        let Some(release) = newest.release else {
            return Err(newest.misfit.unwrap_or_else(|| "no release was found on GitHub".into()));
        };
        let version = release.version.to_string();
        let active = self.shelf.active().unwrap_or_default();
        let active = active.iter().find(|plugin| plugin.id == id && plugin.version == version);
        if active.is_some_and(|active| self.shelf.read(active).is_ok()) {
            let message = format!("The {} plugin {version} is already installed", name(id));
            return Ok(Fetched::Nothing(message));
        }
        let (package, bytes) = visit.load(&release)?;
        let more = newest.misfit.map_or_default(|misfit| format!(". {misfit}"));
        let next = how_to_select(&package.manifest);
        let message = format!("The {} plugin {version} is installed{next}{more}", name(id));
        Ok(Fetched::New(Box::new(package), bytes, message))
    }

    fn update(&self, release: &Release) -> Result<Fetched, String> {
        let Release { id, version, .. } = release;
        self.not_guest(id)?;
        // Another window may have updated the plugin since the question.
        let active = self.shelf.active()?.into_iter().find(|plugin| plugin.id == *id);
        if let Some(PluginVersion { version: own, .. }) = active
            && own.parse().is_ok_and(|own: Version| own >= *version)
        {
            return Ok(Fetched::Nothing(format!("The {} plugin is already at {own}", name(id))));
        }
        let (package, bytes) = Visit::new(self.source).load(release)?;
        let message =
            format!("Updated the {} plugin to {version}. Run restore-plugin to undo", name(id));
        Ok(Fetched::New(Box::new(package), bytes, message))
    }

    /// Returns the newest releases of the active plugins, or of all plugins.
    fn look(&self, all: bool) -> Result<Fetched, String> {
        let active = self.shelf.active()?.into_iter().map(|plugin| plugin.id);
        let mut ids: BTreeSet<_> = active.collect();
        if all {
            ids.extend(catalog::ALL.iter().map(|known| known.id.to_owned()));
        } else {
            ids.retain(|id| self.not_guest(id).is_ok());
        }
        let mut visit = Visit::new(self.source);
        if !ids.is_empty() {
            visit.list()?;
        }
        let newest = |id: String| {
            let newest = visit.newest(&id);
            (id, newest)
        };
        let found = ids.into_iter().map(newest).collect();
        Ok(if all { Fetched::All(found) } else { Fetched::Newest(found) })
    }

    /// Compares the newest releases on GitHub with the active versions.
    fn compare(&self, found: Vec<(String, Result<Newest, String>)>) -> Result<PluginNews, String> {
        let plugins = self.active()?;
        let mut releases = Vec::new();
        let mut notes = Vec::new();
        let is_empty = found.is_empty();
        for (id, newest) in found {
            let newest = newest.unwrap_or_else(|error| {
                notes.push(format!(
                    "Could not check for new versions of the {} plugin: {error}",
                    name(&id)
                ));
                Newest::default()
            });
            notes.extend(newest.misfit);
            let Some(active) = plugins.iter().find(|plugin| plugin.id == id) else { continue };
            let is_newer = |release: &Release| {
                active.version.parse().is_ok_and(|version| release.version > version)
            };
            if let Some(release) = newest.release.filter(is_newer) {
                releases.push((release, active.version.clone()));
            }
        }
        let message = match (releases.as_slice(), notes.as_slice()) {
            _ if is_empty => "No plugin is installed".into(),
            ([], []) => "Every plugin is up to date".into(),
            (_, notes) => notes.join(". "),
        };
        Ok(PluginNews::Newer { plugins, releases, message })
    }

    fn read(&self, plugin: &PluginVersion) -> Result<Vec<u8>, String> {
        if let Some(guest) = self.guests().iter().find(|guest| guest.plugin == *plugin) {
            return Ok(guest.bytes.clone());
        }
        self.shelf.read(plugin).map_err(|error| {
            let name = name(&plugin.id);
            format!("Could not load the {name} plugin: {error}. Run install-plugin to repair it")
        })
    }
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;
    use std::sync::mpsc::Receiver;
    use std::time::Duration;

    use tempfile::TempDir;

    use super::*;
    use crate::releases::tests::Server;
    use crate::shelf::tests::plugin;

    const LONG: Duration = Duration::from_secs(20);

    struct Session {
        server: Server,
        data: TempDir,
        plugins: Plugins,
        active: Vec<String>,
        theme: Option<Theme>,
        mode_line: Option<ModeLinePlugin>,
        keys: Option<KeyTable>,
        news: Receiver<PluginNews>,
    }

    impl Session {
        fn new(server: Server, file: Option<&[u8]>) -> Self {
            Self::with_data(server, tempfile::tempdir().unwrap(), file)
        }

        fn with_data(server: Server, data: TempDir, file: Option<&[u8]>) -> Self {
            let path = data.path().join("file");
            let file = file.map(|bytes| {
                fs::write(&path, bytes).unwrap();
                path.as_path()
            });
            let (sender, news) = channel();
            let settings = Settings::new(data.path());
            let (plugins, active) = Plugins::start_with(
                server.kept_source(),
                data.path(),
                settings,
                file,
                move |news| {
                    let _ = sender.send(news);
                },
            );
            Self {
                server,
                plugins,
                active: shown(&active.plugins),
                theme: active.theme,
                mode_line: active.mode_line,
                keys: active.keys,
                news,
                data,
            }
        }

        fn next(&self) -> PluginNews {
            self.news.recv_timeout(LONG).unwrap()
        }

        fn ask(&self, job: PluginJob) -> PluginNews {
            self.plugins.send(job);
            self.next()
        }

        /// The active plugins after a job, and what the user reads.
        fn change(&self, job: PluginJob) -> (Vec<String>, String) {
            match self.ask(job) {
                PluginNews::Active { plugins, message, .. } => (shown(&plugins), message),
                other => panic!("{other:?}"),
            }
        }

        fn fail(&self, job: PluginJob) -> String {
            match self.ask(job) {
                PluginNews::Failed(message) => message,
                other => panic!("{other:?}"),
            }
        }
    }

    fn shown(active: &[PluginVersion]) -> Vec<String> {
        active.iter().map(|plugin| format!("{} {}", plugin.id, plugin.version)).collect()
    }

    fn install() -> PluginJob {
        PluginJob::Download(Download::Install { id: "a".into() })
    }

    const LOOK: PluginJob = PluginJob::Download(Download::Look { all: false });

    fn version_of(id: &str, version: &str) -> PluginVersion {
        let sha256 = sha256(&plugin(id, version).1);
        PluginVersion { id: id.into(), version: version.into(), sha256, file: None }
    }

    /// The version of a plugin from a file of this session.
    fn loaded(session: &Session, name: &str, version: &str) -> PluginVersion {
        let file = Some(session.data.path().join(name).display().to_string());
        PluginVersion { file, ..version_of("a", version) }
    }

    #[test]
    fn a_plugin_is_installed_updated_and_restored() {
        let mut server = Server::start();
        server.release("a", "1.0.0", "1");
        let mut session = Session::new(server, None);
        assert_eq!(session.active, [""; 0]);
        let (active, message) = session.change(install());
        assert_eq!(active, ["a 1.0.0"]);
        assert_eq!(message, "The a plugin 1.0.0 is installed");
        let bytes = plugin("a", "1.0.0").1;
        assert_eq!(
            session.ask(PluginJob::Read(version_of("a", "1.0.0"))),
            PluginNews::Package(bytes)
        );
        assert_eq!(session.change(install()).1, "The a plugin 1.0.0 is already installed");
        let nothing = "Every plugin is up to date".into();
        let nothing = PluginNews::Newer {
            plugins: vec![version_of("a", "1.0.0")],
            releases: Vec::new(),
            message: nothing,
        };
        assert_eq!(session.ask(LOOK), nothing);

        session.server.release("a", "1.1.0", "1");
        session.server.release("a", "2.0.0", "2");
        let PluginNews::Newer { releases, message, .. } = session.ask(LOOK) else {
            panic!("nothing is newer")
        };
        assert!(message.starts_with("a 2.0.0 requires"), "{message}");
        let [(release, old)] = releases.as_slice() else { panic!("{releases:?}") };
        assert_eq!((release.version.to_string().as_str(), old.as_str()), ("1.1.0", "1.0.0"));
        let (active, message) =
            session.change(PluginJob::Download(Download::Update(release.clone())));
        assert_eq!(active, ["a 1.1.0"]);
        assert_eq!(message, "Updated the a plugin to 1.1.0. Run restore-plugin to undo");
        let (active, message) = session.change(PluginJob::Restore(version_of("a", "1.1.0")));
        assert_eq!(
            (active, message.as_str()),
            (vec!["a 1.0.0".into()], "Restored the a plugin to 1.0.0")
        );
    }

    #[test]
    fn nothing_changes_without_a_connection() {
        let session = Session::new(Server::start(), None);
        let expected = "Could not install the a plugin: no release was found on GitHub. \
                        Files still open as plain text";
        assert_eq!(session.fail(install()), expected);
        session.server.answer("/?per_page=100&page=1", "500 Error", b"");
        assert!(session.fail(install()).contains("HTTP error 500"));
        assert_eq!(Shelf::new(session.data.path()).active().unwrap(), []);
    }

    #[test]
    fn a_failed_install_leaves_the_active_version_alone() {
        let failed = "Could not install the a plugin: ";
        let (session, _) = with_other_window(&["0.9.0"]);
        session.server.answer("/?per_page=100&page=1", "500 Error", b"");
        let expected = format!("{failed}GitHub returned HTTP error 500");
        assert_eq!(session.fail(install()), expected);
        let session = Session::new(Server::start(), Some(&plugin("a", "9.0.0").1));
        let expected = format!("{failed}it is loaded from a file");
        assert_eq!(session.fail(install()), expected);
    }

    #[test]
    fn looking_at_what_is_installed_contacts_nobody() {
        let session = Session::new(Server::start(), None);
        let message = "No plugin is installed".into();
        let nothing = PluginNews::Newer { plugins: Vec::new(), releases: Vec::new(), message };
        assert_eq!(session.ask(LOOK), nothing);
        assert!(
            session.fail(PluginJob::Restore(version_of("a", "1.0.0"))).contains("is not installed")
        );
        assert!(session.server.heard.lock().unwrap().is_empty());
    }

    #[test]
    fn a_file_takes_the_place_of_a_plugin_for_one_session() {
        let bytes = plugin("a", "9.0.0").1;
        let session = Session::new(Server::start(), Some(&bytes));
        assert_eq!(session.active, ["a 9.0.0"]);
        assert_eq!(
            session.ask(PluginJob::Read(loaded(&session, "file", "9.0.0"))),
            PluginNews::Package(bytes)
        );
        for job in [install(), PluginJob::Restore(version_of("a", "9.0.0"))] {
            assert!(session.fail(job).contains("it is loaded from a file"));
        }
        assert_eq!(Shelf::new(session.data.path()).active().unwrap(), []);
        let session = Session::new(Server::start(), Some(b"damaged"));
        assert!(
            matches!(session.next(), PluginNews::Failed(message) if message.contains("damaged"))
        );
        assert_eq!(session.active, [""; 0]);
    }

    #[test]
    fn a_plugin_is_loaded_from_a_file_and_the_installed_one_comes_back() {
        let (session, _) = with_other_window(&["1.0.0"]);
        let write = |name: &str, bytes: &[u8]| {
            let path = session.data.path().join(name);
            fs::write(&path, bytes).unwrap();
            PluginJob::Load(path.display().to_string())
        };
        let load = write("a.tar.gz", &plugin("a", "2.0.0").1);
        let message = "The A plugin 2.0.0 is loaded until the editor closes";
        assert_eq!(session.change(load.clone()), (vec!["a 2.0.0".into()], message.into()));
        let read = PluginJob::Read(loaded(&session, "a.tar.gz", "2.0.0"));
        assert_eq!(session.ask(read), PluginNews::Package(plugin("a", "2.0.0").1));
        assert!(session.fail(install()).contains("it is loaded from a file"));
        // The same file has a new version after a build.
        write("a.tar.gz", &plugin("a", "2.1.0").1);
        assert_eq!(session.change(load).0, ["a 2.1.0"]);
        assert_eq!(Shelf::new(session.data.path()).active().unwrap(), [version_of("a", "1.0.0")]);
        let remove = PluginJob::Remove(loaded(&session, "a.tar.gz", "2.1.0"));
        let message =
            "The a plugin from the file is removed. The installed version 1.0.0 is active";
        assert_eq!(session.change(remove), (vec!["a 1.0.0".into()], message.into()));

        let failed = session.fail(write("b.tar.gz", b"damaged"));
        assert!(failed.starts_with("Could not load ") && failed.contains("b.tar.gz: "), "{failed}");
        let failed = session.fail(PluginJob::Load("~/no/such.wasm".into()));
        assert!(failed.contains("no plugin.toml is in its folder"), "{failed}");
    }

    #[test]
    fn a_built_file_is_loaded_with_its_manifest() {
        let session = Session::new(Server::start(), None);
        let folder = session.data.path().join("own");
        fs::create_dir_all(folder.join("target")).unwrap();
        let manifest = "id = 'a'\nname = 'Own'\nversion = '0.1.0'\ninterface = '1'\n\
                        [code]\nwasm = 'own.wasm'\n[[command]]\nname = 'a-start'\nhelp = 'Helps.'\n";
        fs::write(folder.join("plugin.toml"), manifest).unwrap();
        let built = folder.join("target/own.wasm");
        fs::write(&built, "\0asm").unwrap();
        let news = session.ask(PluginJob::Load(built.display().to_string()));
        let PluginNews::Active { plugins, contents, message } = news else { panic!("{news:?}") };
        assert_eq!(plugins[0].file, Some(built.display().to_string()));
        assert_eq!(contents.manifests[0].name, "Own");
        let expected =
            "The Own plugin 0.1.0 is loaded until the editor closes. Run a-start to start it";
        assert_eq!(message, expected);
    }

    #[test]
    fn a_removed_plugin_is_gone_after_a_restart() {
        let data = tempfile::tempdir().unwrap();
        let (package, bytes) = themed("a");
        let shelf = Shelf::new(data.path());
        shelf.add(&package, &bytes).unwrap();
        fs::write(data.path().join("settings.toml"), "theme = 'a'").unwrap();
        let session = Session::with_data(Server::start(), data, None);
        assert!(session.theme.is_some());
        let own = shelf.active().unwrap().remove(0);
        let (active, message) = session.change(PluginJob::Remove(own.clone()));
        assert_eq!((active, message.as_str()), (vec![], "The a plugin is removed"));
        let expected = "Could not remove the a plugin: it is not installed";
        assert_eq!(session.fail(PluginJob::Remove(own)), expected);
        let session = Session::with_data(session.server, session.data, None);
        assert_eq!((session.active.len(), session.theme), (0, None));
    }

    #[test]
    fn a_check_of_all_plugins_also_finds_those_that_are_not_installed() {
        let (mut session, _) = with_other_window(&["1.0.0"]);
        session.server.release("a", "1.1.0", "1");
        session.server.release("go", "1.0.0", "1");
        session.server.release("rust", "9.0.0", "2");
        let news = session.ask(PluginJob::Download(Download::Look { all: true }));
        let PluginNews::Newest(found) = news else { panic!("{news:?}") };
        let newest = |id: &str| found.iter().find(|(own, _)| own == id).unwrap().1.clone().unwrap();
        let version = |id: &str| newest(id).release.map(|release| release.version.to_string());
        assert_eq!(version("a").unwrap(), "1.1.0");
        assert_eq!(version("go").unwrap(), "1.0.0");
        assert_eq!(newest("python"), Newest::default());
        assert_eq!(version("rust"), None);
        let misfit = newest("rust").misfit.unwrap();
        assert!(misfit.starts_with("rust 9.0.0 requires plugin interface ^2"), "{misfit}");
    }

    #[test]
    fn a_damaged_package_can_be_repaired() {
        let mut server = Server::start();
        server.release("a", "1.0.0", "1");
        let session = Session::new(server, None);
        session.change(install());
        fs::write(session.data.path().join("plugins/a-1.0.0.tar.gz"), "damaged").unwrap();
        let bytes = plugin("a", "1.0.0").1;
        let read = PluginJob::Read(version_of("a", "1.0.0"));
        assert!(session.fail(read.clone()).ends_with("Run install-plugin to repair it"));
        assert_eq!(session.change(install()).1, "The a plugin 1.0.0 is installed");
        assert_eq!(session.ask(read), PluginNews::Package(bytes));
    }
    /// A session with a plugin, and another window on the same computer.
    fn with_other_window(versions: &[&str]) -> (Session, Shelf) {
        let mut server = Server::start();
        server.release("a", "1.0.0", "1");
        let session = Session::new(server, None);
        let shelf = Shelf::new(session.data.path());
        for version in versions {
            let (package, bytes) = plugin("a", version);
            shelf.add(&package, &bytes).unwrap();
        }
        (session, shelf)
    }

    #[test]
    fn the_host_gets_what_this_window_has_after_an_update_in_another_one() {
        let (session, _) = with_other_window(&["1.0.0", "1.1.0"]);
        let news = session.ask(PluginJob::Read(version_of("a", "1.0.0")));
        assert_eq!(news, PluginNews::Package(plugin("a", "1.0.0").1));
    }

    #[test]
    fn going_back_starts_from_the_version_of_this_window() {
        let (session, _) = with_other_window(&["0.9.0", "1.1.0", "1.0.0"]);
        let (active, _) = session.change(PluginJob::Restore(version_of("a", "1.1.0")));
        assert_eq!(active, ["a 1.0.0"]);
    }

    #[test]
    fn an_update_in_another_window_is_taken_over() {
        let (mut session, shelf) = with_other_window(&["1.0.0"]);
        session.server.release("a", "1.1.0", "1");
        let PluginNews::Newer { releases, .. } = session.ask(LOOK) else { panic!("no news") };
        let (package, bytes) = plugin("a", "1.2.0");
        shelf.add(&package, &bytes).unwrap();
        let update = Download::Update(releases[0].0.clone());
        let (active, message) = session.change(PluginJob::Download(update));
        assert_eq!(
            (active, message.as_str()),
            (vec!["a 1.2.0".into()], "The a plugin is already at 1.2.0")
        );
        let PluginNews::Newer { plugins, releases, .. } = session.ask(LOOK) else {
            panic!("no news")
        };
        assert_eq!((shown(&plugins), releases), (vec!["a 1.2.0".into()], vec![]));
    }

    #[test]
    fn a_plugin_that_cannot_be_looked_up_hides_no_other() {
        let (mut session, shelf) = with_other_window(&["1.0.0"]);
        let (package, bytes) = plugin("b", "1.0.0");
        shelf.add(&package, &bytes).unwrap();
        session.server.release("a", "1.1.0", "1");
        session.server.release("b", "1.1.0", "1");
        session.server.answer("/a-v1.1.0/plugin.toml", "500 Error", b"");
        let PluginNews::Newer { releases, message, .. } = session.ask(LOOK) else {
            panic!("no news")
        };
        assert_eq!(releases[0].0.id, "b");
        assert!(
            message.starts_with("Could not check for new versions of the a plugin: "),
            "{message}"
        );
    }

    fn themed(id: &str) -> (Package, Vec<u8>) {
        let file = include_bytes!("../../../plugins/themes/adwaita/theme.toml");
        let manifest = format!(
            "id = '{id}'\nname = 'A'\nversion = '1.0.0'\ninterface = '1'\ntheme = 'theme.toml'\n"
        );
        let files = [("plugin.toml", manifest.as_bytes()), ("theme.toml", file)];
        text_editor_plugin::pack(&files.map(|(name, file)| (name.into(), file.to_vec())).into())
            .unwrap()
    }

    /// A plugin with a key table of one mode, where `u` runs these steps.
    fn keyed(id: &str, steps: &str) -> (Package, Vec<u8>) {
        let start = ["file", "prompt", "view", "input", "selection", "target"];
        let start = start.map(|place| format!("{place} = 'a'\n")).concat();
        let table = format!(
            "[start]\n{start}\n[mode.a]\ntag = 'A'\nkeys = ['a']\n\n[set.a]\nu = '{steps}'\n"
        );
        let manifest = format!(
            "id = '{id}'\nname = 'A'\nversion = '1.0.0'\ninterface = '1'\nkeys = 'keys.toml'\n"
        );
        let files = [("plugin.toml", manifest), ("keys.toml", table)];
        text_editor_plugin::pack(&files.map(|(name, file)| (name.into(), file.into())).into())
            .unwrap()
    }

    fn ids<T>(files: &[PluginFile<T>]) -> Vec<&str> {
        files.iter().map(|file| file.id.as_str()).collect()
    }

    /// A plugin with the mode lines `first` and `second`.
    fn with_mode_lines(id: &str) -> (Package, Vec<u8>) {
        let manifest = format!(
            "id = '{id}'\nname = 'A'\nversion = '1.0.0'\ninterface = '1'\n\
            mode-lines = ['first.toml', 'second.toml']\n"
        );
        let mode_line = |about: &str| {
            format!(
                "about = '{about}'\nleft = [[{{ field = 'name' }}]]\nright = []\n\
                space = {{ height = 24, text = 12, gap = 18, near = 6 }}\n\
                bar = {{ active = 'bar', idle = 'idle-bar' }}\n"
            )
        };
        let files = [
            ("plugin.toml", manifest),
            ("first.toml", mode_line("The first one.")),
            ("second.toml", mode_line("The second one.")),
        ];
        text_editor_plugin::pack(&files.map(|(name, text)| (name.into(), text.into())).into())
            .unwrap()
    }

    #[test]
    fn a_mode_line_and_a_theme_are_selected_independently() {
        let data = tempfile::tempdir().unwrap();
        for (package, bytes) in [themed("b"), with_mode_lines("c")] {
            Shelf::new(data.path()).add(&package, &bytes).unwrap();
        }
        let session = Session::with_data(Server::start(), data, None);
        assert_eq!((&session.theme, &session.mode_line), (&None, &None));
        session.ask(PluginJob::KeepTheme(Some("b".into())));
        let PluginNews::Contents(Contents { themes, mode_lines, .. }) =
            session.ask(PluginJob::KeepModeLine(Some("c/second".into())))
        else {
            panic!()
        };
        assert_eq!((ids(&themes), ids(&mode_lines)), (vec!["b"], vec!["c/first", "c/second"]));

        let session = Session::with_data(session.server, session.data, None);
        assert_eq!(session.mode_line.as_ref(), Some(&mode_lines[1]));
        assert_eq!(session.theme.as_ref(), Some(&themes[0]));
        session.ask(PluginJob::KeepTheme(None));
        let session = Session::with_data(session.server, session.data, None);
        assert_eq!((session.theme, session.mode_line.as_ref()), (None, Some(&mode_lines[1])));
    }

    #[test]
    fn a_removed_mode_line_is_gone_after_a_restart() {
        let data = tempfile::tempdir().unwrap();
        let shelf = Shelf::new(data.path());
        for (package, bytes) in [themed("b"), with_mode_lines("c")] {
            shelf.add(&package, &bytes).unwrap();
        }
        fs::write(data.path().join("settings.toml"), "mode-line = 'c/second'\ntheme = 'b'")
            .unwrap();
        let session = Session::with_data(Server::start(), data, None);
        assert!(session.mode_line.is_some());
        let own = shelf.active().unwrap().into_iter().find(|plugin| plugin.id == "c").unwrap();
        let (active, message) = session.change(PluginJob::Remove(own));
        assert_eq!((active.len(), message.as_str()), (1, "The c plugin is removed"));
        let session = Session::with_data(session.server, session.data, None);
        assert_eq!((session.theme.is_some(), &session.mode_line), (true, &None));
        // The next start has no message about a missing plugin.
        assert!(matches!(session.ask(PluginJob::Contents), PluginNews::Contents(_)));
    }

    #[test]
    fn the_window_knows_the_errors_of_a_language_from_the_start() {
        let read = |manifest: &str| {
            let files = [("plugin.toml".to_owned(), manifest.as_bytes().to_vec())];
            text_editor_plugin::pack(&files.into()).unwrap()
        };
        let head = "id = 'a'\nname = 'A'\nversion = '1.0.0'\ninterface = '1'\n";
        let (package, bytes) = read(&format!("{head}position = 'in {{file}} line {{line}}'\n"));
        let data = tempfile::tempdir().unwrap();
        Shelf::new(data.path()).add(&package, &bytes).unwrap();
        let session = Session::with_data(Server::start(), data, None);
        let PluginNews::Contents(contents) = session.next() else { panic!() };
        assert!(contents.manifests[0].position.is_some());
    }

    #[test]
    fn the_first_mode_line_of_a_plugin_is_its_default() {
        let data = tempfile::tempdir().unwrap();
        let (package, bytes) = with_mode_lines("c");
        Shelf::new(data.path()).add(&package, &bytes).unwrap();
        fs::write(data.path().join("settings.toml"), "mode-line = 'c'").unwrap();
        let session = Session::with_data(Server::start(), data, None);
        let own = session.mode_line.unwrap();
        assert_eq!((own.id.as_str(), own.name.as_str()), ("c/first", "The first one."));
    }

    #[test]
    fn a_mode_line_without_its_plugin_is_reported() {
        for (setting, expected) in [
            ("a", "the a plugin is not installed"),
            ("a/first", "the a plugin is not installed"),
            ("b", "the b plugin lacks a mode line"),
            ("c/third", "the c plugin lacks a mode line third"),
        ] {
            let data = tempfile::tempdir().unwrap();
            for (package, bytes) in [themed("b"), with_mode_lines("c")] {
                Shelf::new(data.path()).add(&package, &bytes).unwrap();
            }
            let text = format!("mode-line = '{setting}'");
            fs::write(data.path().join("settings.toml"), text).unwrap();
            let session = Session::with_data(Server::start(), data, None);
            assert_eq!(session.mode_line, None);
            let PluginNews::Failed(message) = session.next() else { panic!("no message") };
            assert_eq!(message, format!("Could not load the mode line: {expected}"));
        }
    }

    #[test]
    fn a_file_with_a_mode_line_is_used_for_one_session() {
        let session = Session::new(Server::start(), Some(&with_mode_lines("c").1));
        assert_eq!(session.mode_line.as_ref().map(|own| own.id.as_str()), Some("c/first"));
        let settings = Settings::new(session.data.path());
        assert_eq!(settings.plugin(LookPart::ModeLine), Ok(None));
    }

    #[test]
    fn the_theme_stays_after_a_restart() {
        let data = tempfile::tempdir().unwrap();
        for (package, bytes) in [themed("b"), themed("c"), plugin("a", "1.0.0")] {
            Shelf::new(data.path()).add(&package, &bytes).unwrap();
        }
        let session = Session::with_data(Server::start(), data, None);
        assert_eq!(session.theme, None);
        let PluginNews::Contents(Contents { themes, code, .. }) = session.ask(PluginJob::Contents)
        else {
            panic!()
        };
        assert_eq!((ids(&themes), code), (vec!["b", "c"], Vec::new()));
        let PluginNews::Contents(_) = session.ask(PluginJob::KeepTheme(Some("c".into()))) else {
            panic!()
        };

        let session = Session::with_data(session.server, session.data, None);
        assert_eq!(session.theme.as_ref(), Some(&themes[1]));
        session.ask(PluginJob::KeepTheme(None));
        assert_eq!(Session::with_data(session.server, session.data, None).theme, None);
    }

    #[test]
    fn a_theme_without_its_plugin_is_reported() {
        for (theme, expected) in [
            ("theme = 'b'", "Could not load the theme: the b plugin is not installed"),
            ("theme = 'a'", "Could not load the theme: the a plugin lacks a theme"),
            ("theme =", "Could not load the theme: settings.toml is not valid: "),
        ] {
            let data = tempfile::tempdir().unwrap();
            let (package, bytes) = plugin("a", "1.0.0");
            Shelf::new(data.path()).add(&package, &bytes).unwrap();
            fs::write(data.path().join("settings.toml"), theme).unwrap();
            let session = Session::with_data(Server::start(), data, None);
            assert_eq!((&session.theme, session.active.len()), (&None, 1));
            let PluginNews::Failed(message) = session.next() else { panic!("no message") };
            assert!(message.starts_with(expected), "{message}");
        }
    }

    #[test]
    fn a_file_with_a_theme_is_used_for_one_session() {
        let data = tempfile::tempdir().unwrap();
        fs::write(data.path().join("settings.toml"), "theme = 'other'").unwrap();
        let session = Session::with_data(Server::start(), data, Some(&themed("b").1));
        assert_eq!(session.theme.as_ref().map(|theme| theme.id.as_str()), Some("b"));
        let settings = Settings::new(session.data.path());
        assert_eq!(settings.plugin(LookPart::Theme), Ok(Some("other".into())));
    }

    #[test]
    fn the_keys_stay_after_a_restart_until_their_plugin_is_removed() {
        let data = tempfile::tempdir().unwrap();
        for (package, bytes) in [keyed("b", "undo"), keyed("c", "redo"), keyed("d", "undoo")] {
            Shelf::new(data.path()).add(&package, &bytes).unwrap();
        }
        let session = Session::with_data(Server::start(), data, None);
        assert_eq!(session.keys, None);
        let news = session.ask(PluginJob::KeepKeys(Some("c".into())));
        let PluginNews::Contents(Contents { keys, .. }) = news else { panic!("{news:?}") };
        // The table with an unknown command is not in the list.
        assert_eq!(keys.iter().map(|table| table.id.as_str()).collect::<Vec<_>>(), ["b", "c"]);

        let session = Session::with_data(session.server, session.data, None);
        assert_eq!(session.keys.as_ref(), Some(&keys[1]));
        let plugins = Shelf::new(session.data.path()).active().unwrap();
        session.change(PluginJob::Remove(plugins[1].clone()));
        let settings = Settings::new(session.data.path());
        assert_eq!(settings.plugin(LookPart::Keys), Ok(None));
        assert_eq!(Session::with_data(session.server, session.data, None).keys, None);
    }

    #[test]
    fn a_wrong_key_table_is_refused_with_its_line() {
        let data = tempfile::tempdir().unwrap();
        let (package, bytes) = keyed("b", "undoo");
        Shelf::new(data.path()).add(&package, &bytes).unwrap();
        fs::write(data.path().join("settings.toml"), "keys = 'b'").unwrap();
        let session = Session::with_data(Server::start(), data, Some(&bytes));
        assert_eq!(session.keys, None);
        let message = "line 14 of its keys: \"undoo\" is not a step or a command";
        let PluginNews::Failed(told) = session.next() else { panic!("no message") };
        assert_eq!(told, format!("Could not load the key table: {message}"));
        let file = session.data.path().join("file").display().to_string();
        let PluginNews::Failed(told) = session.ask(PluginJob::Load(file.clone())) else {
            panic!("no message")
        };
        assert_eq!(told, format!("Could not load {file}: {message}"));
    }

    #[test]
    fn a_slow_network_holds_up_no_installed_plugin() {
        // It takes a connection and never answers.
        let silent = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut server = Server::start();
        server.address = format!("http://{}", silent.local_addr().unwrap());
        let session = Session::new(server, None);
        let (package, bytes) = plugin("a", "1.0.0");
        Shelf::new(session.data.path()).add(&package, &bytes).unwrap();
        session.plugins.send(LOOK);
        let news = session.ask(PluginJob::Read(version_of("a", "1.0.0")));
        assert_eq!(news, PluginNews::Package(bytes));
    }
}
