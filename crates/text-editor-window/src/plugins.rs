use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::{Sender, channel};
use std::thread;

use text_editor_plugin::{CodeCommand, Package, Right, ThemeFile, Version, sha256};
use text_editor_protocol::PluginVersion;

use crate::catalog::name;
use crate::releases::{Newest, Release, Source, Visit};
use crate::settings::Settings;
use crate::shelf::Shelf;

/// A job for the plugin threads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PluginJob {
    Download(Download),
    /// Restores the version before the one that is active in this window.
    Restore(PluginVersion),
    /// Reads a package for the host.
    Read(PluginVersion),
    /// Reads the themes and the commands of the active plugins.
    Contents,
    /// Saves the ID of the selected theme, or `None` for the look without a theme.
    KeepTheme(Option<String>),
}

/// The theme of an active plugin.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Theme {
    /// The ID of its plugin.
    pub id: String,
    pub name: String,
    pub file: ThemeFile,
}

impl Theme {
    fn read(package: &Package) -> Result<Option<Self>, String> {
        let (id, name) = (package.manifest.id.clone(), package.manifest.name.clone());
        Ok(package.theme()?.map(|file| Self { id, name, file }))
    }
}

/// The commands and the rights of an active plugin with code.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Code {
    /// The ID of the plugin.
    pub id: String,
    pub name: String,
    pub rights: Vec<Right>,
    pub commands: Vec<CodeCommand>,
}

impl Code {
    fn read(package: &Package) -> Option<Self> {
        let manifest = &package.manifest;
        Some(Self {
            id: manifest.id.clone(),
            name: manifest.name.clone(),
            rights: manifest.code.as_ref()?.rights.clone(),
            commands: manifest.commands.clone(),
        })
    }
}

/// The parts of the active plugins that the window uses itself.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Contents {
    pub themes: Vec<Theme>,
    pub code: Vec<Code>,
}

/// A job that connects to GitHub.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Download {
    /// Installs the newest compatible release.
    Install {
        id: String,
    },
    /// Checks for newer releases of the active plugins.
    Look,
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
    Failed(String),
}

/// A plugin from a package file, which is active for one session.
struct Guest {
    plugin: PluginVersion,
    bytes: Vec<u8>,
}

impl Guest {
    fn read(file: &Path) -> Result<Self, String> {
        let bytes = fs::read(file).map_err(|error| error.to_string())?;
        let manifest = Package::read(&bytes)?.manifest;
        let version = manifest.version.to_string();
        let plugin = PluginVersion { id: manifest.id, version, sha256: sha256(&bytes) };
        Ok(Self { plugin, bytes })
    }
}

/// A task for the thread that manages the stored packages.
enum Task {
    Restore(PluginVersion),
    Read(PluginVersion),
    Contents,
    KeepTheme(Option<String>),
    Fetched(Result<Fetched, String>),
}

/// The result of a job on the download thread.
enum Fetched {
    /// A downloaded package, and the message for the user after its installation.
    New(Box<Package>, Vec<u8>, String),
    /// The message for the user when there is nothing to install.
    Nothing(String),
    /// The ID and the newest compatible release of each plugin.
    Newest(Vec<(String, Result<Newest, String>)>),
}

/// The installed plugins. One thread manages the stored packages and reports the results, and
/// another one connects to GitHub, so that a slow network does not delay an installed plugin.
#[derive(Debug)]
pub struct Plugins {
    tasks: Sender<Task>,
    downloads: Sender<Download>,
}

/// The active plugins and the selected theme, for the first frame of the window.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Active {
    pub plugins: Vec<PluginVersion>,
    /// The selected theme.
    pub theme: Option<Theme>,
}

impl Plugins {
    /// Starts the threads, and returns the active plugins. `file` is a package that replaces the
    /// installed plugin for this session. If it has a theme, the session uses that one.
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
        let keeper = Arc::new(Keeper { source, shelf: Shelf::new(data), settings, guest });
        let plugins = keeper.active().unwrap_or_else(|error| {
            tell(PluginNews::Failed(format!("Could not load the installed plugins: {error}")));
            keeper.guest.iter().map(|guest| guest.plugin.clone()).collect()
        });
        let theme = keeper.theme(&plugins).unwrap_or_else(|error| {
            tell(PluginNews::Failed(format!("Could not load the theme: {error}")));
            None
        });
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
            // The first frame needs only the theme, and a package with code is large.
            let contents = keeper.contents(&first);
            if !contents.code.is_empty() {
                tell(PluginNews::Contents(contents));
            }
            for task in waiting {
                tell(keeper.work(task).unwrap_or_else(PluginNews::Failed));
            }
        });
        (Self { tasks, downloads }, Active { plugins, theme })
    }

    pub fn send(&self, job: PluginJob) {
        let task = match job {
            PluginJob::Download(download) => {
                let _ = self.downloads.send(download);
                return;
            }
            PluginJob::Restore(plugin) => Task::Restore(plugin),
            PluginJob::Read(plugin) => Task::Read(plugin),
            PluginJob::Contents => Task::Contents,
            PluginJob::KeepTheme(theme) => Task::KeepTheme(theme),
        };
        let _ = self.tasks.send(task);
    }
}

struct Keeper {
    source: Source<'static>,
    shelf: Shelf,
    settings: Settings,
    guest: Option<Guest>,
}

impl Keeper {
    /// Returns the theme of the package that replaces a plugin for this session, or else the one
    /// in the settings.
    fn theme(&self, active: &[PluginVersion]) -> Result<Option<Theme>, String> {
        if let Some(guest) = &self.guest
            && let Some(theme) = Theme::read(&Package::read(&guest.bytes)?)?
        {
            return Ok(Some(theme));
        }
        let Some(id) = self.settings.theme()? else { return Ok(None) };
        let plugin = active.iter().find(|plugin| plugin.id == id);
        let plugin = plugin.ok_or_else(|| format!("the {} plugin is not installed", name(&id)))?;
        let theme = Theme::read(&Package::read(&self.read(plugin)?)?)?;
        theme.map(Some).ok_or_else(|| format!("the {} plugin lacks a theme", name(&id)))
    }

    /// Returns the themes and the commands of the active plugins. A package that cannot be read is
    /// left out, because the host reports it.
    fn contents(&self, active: &[PluginVersion]) -> Contents {
        let mut contents = Contents::default();
        for plugin in active {
            let Ok(package) = self.read(plugin).and_then(|bytes| Package::read(&bytes)) else {
                continue;
            };
            contents.themes.extend(Theme::read(&package).ok().flatten());
            contents.code.extend(Code::read(&package));
        }
        contents
    }

    fn active(&self) -> Result<Vec<PluginVersion>, String> {
        let mut active = self.shelf.active()?;
        if let Some(guest) = &self.guest {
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
            Download::Look => self
                .look()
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
            Task::Read(plugin) => self.read(&plugin).map(PluginNews::Package),
            Task::Contents => Ok(PluginNews::Contents(self.contents(&self.active()?))),
            Task::KeepTheme(theme) => {
                let kept = self.settings.set_theme(theme.as_deref());
                kept.map_err(|error| format!("Could not save the theme: {error}"))?;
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
                    self.shelf.add(&package, &bytes).map_err(failed)?;
                    self.tell_active(message)
                }
                Fetched::Nothing(message) => self.tell_active(message),
                Fetched::Newest(found) => self.compare(found),
            },
        }
    }

    fn tell_active(&self, message: String) -> Result<PluginNews, String> {
        let plugins = self.active()?;
        Ok(PluginNews::Active { contents: self.contents(&plugins), plugins, message })
    }

    fn not_guest(&self, id: &str) -> Result<(), String> {
        match &self.guest {
            Some(guest) if guest.plugin.id == id => Err("it was loaded with --plugin".into()),
            _ => Ok(()),
        }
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
        let theme =
            if package.manifest.theme.is_some() { ". Run select-theme to use it" } else { "" };
        let message = format!("The {} plugin {version} is installed{theme}{more}", name(id));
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

    fn look(&self) -> Result<Fetched, String> {
        let mut active = self.shelf.active()?;
        active.retain(|plugin| self.not_guest(&plugin.id).is_ok());
        let mut visit = Visit::new(self.source);
        if !active.is_empty() {
            visit.list()?;
        }
        let newest = |plugin: PluginVersion| {
            let newest = visit.newest(&plugin.id);
            (plugin.id, newest)
        };
        Ok(Fetched::Newest(active.into_iter().map(newest).collect()))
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
        if let Some(guest) = self.guest.as_ref().filter(|guest| guest.plugin == *plugin) {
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

    const LOOK: PluginJob = PluginJob::Download(Download::Look);

    fn version_of(id: &str, version: &str) -> PluginVersion {
        let sha256 = sha256(&plugin(id, version).1);
        PluginVersion { id: id.into(), version: version.into(), sha256 }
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
        let expected = format!("{failed}it was loaded with --plugin");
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
            session.ask(PluginJob::Read(version_of("a", "9.0.0"))),
            PluginNews::Package(bytes)
        );
        for job in [install(), PluginJob::Restore(version_of("a", "9.0.0"))] {
            assert!(session.fail(job).contains("it was loaded with --plugin"));
        }
        assert_eq!(Shelf::new(session.data.path()).active().unwrap(), []);
        let session = Session::new(Server::start(), Some(b"damaged"));
        assert!(
            matches!(session.next(), PluginNews::Failed(message) if message.contains("damaged"))
        );
        assert_eq!(session.active, [""; 0]);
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
        let file = include_bytes!("../../../plugins/adwaita/theme.toml");
        let manifest = format!(
            "id = '{id}'\nname = 'A'\nversion = '1.0.0'\ninterface = '1'\ntheme = 'theme.toml'\n"
        );
        let files = [("plugin.toml", manifest.as_bytes()), ("theme.toml", file)];
        text_editor_plugin::pack(&files.map(|(name, file)| (name.into(), file.to_vec())).into())
            .unwrap()
    }

    fn ids(themes: &[Theme]) -> Vec<&str> {
        themes.iter().map(|theme| theme.id.as_str()).collect()
    }

    #[test]
    fn the_theme_stays_after_a_restart() {
        let data = tempfile::tempdir().unwrap();
        for (package, bytes) in [themed("b"), themed("c"), plugin("a", "1.0.0")] {
            Shelf::new(data.path()).add(&package, &bytes).unwrap();
        }
        let session = Session::with_data(Server::start(), data, None);
        assert_eq!(session.theme, None);
        let PluginNews::Contents(Contents { themes, code }) = session.ask(PluginJob::Contents)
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
        assert_eq!(settings.theme(), Ok(Some("other".into())));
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
