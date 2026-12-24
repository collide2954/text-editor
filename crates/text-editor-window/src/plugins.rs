use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::{Sender, channel};
use std::thread;

use text_editor_plugin::{Package, Version, sha256};
use text_editor_protocol::PluginVersion;

use crate::catalog::name;
use crate::releases::{Newest, Release, Source, Visit};
use crate::shelf::Shelf;

/// What the editor wants from its plugins.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PluginJob {
    Download(Download),
    /// Goes back to the version before the one that this window has.
    Restore(PluginVersion),
    /// Reads a package for the host.
    Read(PluginVersion),
}

/// What contacts GitHub.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Download {
    /// Gets the newest version that fits this editor.
    Install {
        id: String,
    },
    /// Looks for newer versions of the active plugins.
    Look,
    Update(Release),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PluginNews {
    /// These plugins are active from now on.
    Active {
        plugins: Vec<PluginVersion>,
        message: String,
    },
    /// A package for the host.
    Package(Vec<u8>),
    /// What is newer than an active version, with that version. Another window can have changed
    /// which ones are active.
    Newer {
        plugins: Vec<PluginVersion>,
        releases: Vec<(Release, String)>,
        message: String,
    },
    Failed(String),
}

/// A plugin from a file, for one session.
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

/// Something for the thread with the shelf.
enum Task {
    Restore(PluginVersion),
    Read(PluginVersion),
    Fetched(Result<Fetched, String>),
}

/// What the thread for downloads has found.
enum Fetched {
    /// A new package, with what the user reads about it.
    New(Box<Package>, Vec<u8>, String),
    /// The shelf has it already.
    Nothing(String),
    /// The newest version of each plugin.
    Newest(Vec<(String, Result<Newest, String>)>),
}

/// The plugins on this computer. One thread has the shelf and tells the news, and another one waits
/// for GitHub, so that a slow network holds up no installed plugin.
#[derive(Debug)]
pub struct Plugins {
    tasks: Sender<Task>,
    downloads: Sender<Download>,
}

impl Plugins {
    /// Starts the threads, and returns the plugins that are active now. The file has a package that
    /// takes the place of an installed one for this session.
    pub fn start(
        data: &Path,
        file: Option<&Path>,
        tell: impl FnMut(PluginNews) + Send + 'static,
    ) -> (Self, Vec<PluginVersion>) {
        Self::start_with(Source::GITHUB, data, file, tell)
    }

    fn start_with(
        source: Source<'static>,
        data: &Path,
        file: Option<&Path>,
        mut tell: impl FnMut(PluginNews) + Send + 'static,
    ) -> (Self, Vec<PluginVersion>) {
        let guest = file.and_then(|file| {
            let failed = |error| tell(PluginNews::Failed(format!("{}: {error}", file.display())));
            Guest::read(file).map_err(failed).ok()
        });
        let keeper = Arc::new(Keeper { source, shelf: Shelf::new(data), guest });
        let active = keeper.active().unwrap_or_else(|error| {
            tell(PluginNews::Failed(format!("No plugin is active, because of {error}")));
            keeper.guest.iter().map(|guest| guest.plugin.clone()).collect()
        });
        let (tasks, waiting) = channel();
        let (downloads, wanted) = channel();
        let (own, results) = (Arc::clone(&keeper), tasks.clone());
        thread::spawn(move || {
            for download in wanted {
                let _ = results.send(Task::Fetched(own.fetch(download)));
            }
        });
        thread::spawn(move || {
            for task in waiting {
                tell(keeper.work(task).unwrap_or_else(PluginNews::Failed));
            }
        });
        (Self { tasks, downloads }, active)
    }

    pub fn send(&self, job: PluginJob) {
        let task = match job {
            PluginJob::Download(download) => {
                let _ = self.downloads.send(download);
                return;
            }
            PluginJob::Restore(plugin) => Task::Restore(plugin),
            PluginJob::Read(plugin) => Task::Read(plugin),
        };
        let _ = self.tasks.send(task);
    }
}

struct Keeper {
    source: Source<'static>,
    shelf: Shelf,
    guest: Option<Guest>,
}

impl Keeper {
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
                let name = name(&id);
                format!(
                    "The {name} plugin was not installed: {error}. Files still open as plain text."
                )
            }),
            Download::Look => self
                .look()
                .map_err(|error| format!("The search for new versions did not work: {error}")),
            Download::Update(release) => self.update(&release).map_err(|error| {
                format!("The {} plugin was not updated: {error}", name(&release.id))
            }),
        }
    }

    fn work(&self, task: Task) -> Result<PluginNews, String> {
        match task {
            Task::Restore(plugin) => {
                let id = &plugin.id;
                let failed = |error| format!("The {} plugin stays as it is: {error}", name(id));
                let version = self.not_guest(id).and_then(|()| self.shelf.go_back(&plugin));
                let version = version.map_err(failed)?;
                self.tell_active(format!("The {} plugin is {version} again", name(id)))
            }
            Task::Read(plugin) => self.read(&plugin).map(PluginNews::Package),
            Task::Fetched(fetched) => match fetched? {
                Fetched::New(package, bytes, message) => {
                    let failed = |error| {
                        format!(
                            "The {} plugin was not installed: {error}",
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
        Ok(PluginNews::Active { plugins: self.active()?, message })
    }

    fn not_guest(&self, id: &str) -> Result<(), String> {
        match &self.guest {
            Some(guest) if guest.plugin.id == id => Err("this session has it from a file".into()),
            _ => Ok(()),
        }
    }

    fn install(&self, id: &str) -> Result<Fetched, String> {
        self.not_guest(id)?;
        let mut visit = Visit::new(self.source);
        visit.list()?;
        let newest = visit.newest(id)?;
        let Some(release) = newest.release else {
            return Err(newest.misfit.unwrap_or_else(|| "GitHub has no release of it".into()));
        };
        let version = release.version.to_string();
        let active = self.shelf.active().unwrap_or_default();
        let active = active.iter().find(|plugin| plugin.id == id && plugin.version == version);
        if active.is_some_and(|active| self.shelf.read(active).is_ok()) {
            let message = format!("The {} plugin {version} was already installed", name(id));
            return Ok(Fetched::Nothing(message));
        }
        let (package, bytes) = visit.load(&release)?;
        let more = newest.misfit.map_or_default(|misfit| format!(". {misfit}"));
        let message = format!("The {} plugin {version} is installed{more}", name(id));
        Ok(Fetched::New(Box::new(package), bytes, message))
    }

    fn update(&self, release: &Release) -> Result<Fetched, String> {
        let Release { id, version, .. } = release;
        self.not_guest(id)?;
        // Another window can have done it since the question.
        let active = self.shelf.active()?.into_iter().find(|plugin| plugin.id == *id);
        if let Some(PluginVersion { version: own, .. }) = active
            && own.parse().is_ok_and(|own: Version| own >= *version)
        {
            return Ok(Fetched::Nothing(format!("The {} plugin is {own} now", name(id))));
        }
        let (package, bytes) = Visit::new(self.source).load(release)?;
        let message =
            format!("The {} plugin is {version} now. restore-plugin goes back.", name(id));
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

    /// Compares what GitHub has with the versions that are active now.
    fn compare(&self, found: Vec<(String, Result<Newest, String>)>) -> Result<PluginNews, String> {
        let plugins = self.active()?;
        let mut releases = Vec::new();
        let mut notes = Vec::new();
        let is_empty = found.is_empty();
        for (id, newest) in found {
            let newest = newest.unwrap_or_else(|error| {
                notes.push(format!("The search for {} did not work: {error}", name(&id)));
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
            format!("The {name} plugin does not work: {error}. install-plugin repairs it.")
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
        news: Receiver<PluginNews>,
    }

    impl Session {
        fn new(server: Server, file: Option<&[u8]>) -> Self {
            let data = tempfile::tempdir().unwrap();
            let path = data.path().join("file");
            let file = file.map(|bytes| {
                fs::write(&path, bytes).unwrap();
                path.as_path()
            });
            let (sender, news) = channel();
            let (plugins, active) =
                Plugins::start_with(server.kept_source(), data.path(), file, move |news| {
                    let _ = sender.send(news);
                });
            Self { server, plugins, active: shown(&active), news, data }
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
                PluginNews::Active { plugins, message } => (shown(&plugins), message),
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
        assert_eq!(session.change(install()).1, "The a plugin 1.0.0 was already installed");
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
        assert!(message.starts_with("a 2.0.0 needs"), "{message}");
        let [(release, old)] = releases.as_slice() else { panic!("{releases:?}") };
        assert_eq!((release.version.to_string().as_str(), old.as_str()), ("1.1.0", "1.0.0"));
        let (active, message) =
            session.change(PluginJob::Download(Download::Update(release.clone())));
        assert_eq!(active, ["a 1.1.0"]);
        assert_eq!(message, "The a plugin is 1.1.0 now. restore-plugin goes back.");
        let (active, message) = session.change(PluginJob::Restore(version_of("a", "1.1.0")));
        assert_eq!(
            (active, message.as_str()),
            (vec!["a 1.0.0".into()], "The a plugin is 1.0.0 again")
        );
    }

    #[test]
    fn nothing_changes_without_a_connection() {
        let session = Session::new(Server::start(), None);
        let expected = "The a plugin was not installed: GitHub has no release of it. \
                        Files still open as plain text.";
        assert_eq!(session.fail(install()), expected);
        session.server.answer("/?per_page=100&page=1", "500 Error", b"");
        assert!(session.fail(install()).contains("the error 500"));
        assert_eq!(Shelf::new(session.data.path()).active().unwrap(), []);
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
            assert!(session.fail(job).contains("this session has it from a file"));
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
        assert!(session.fail(read.clone()).ends_with("install-plugin repairs it."));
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
            (vec!["a 1.2.0".into()], "The a plugin is 1.2.0 now")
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
        assert!(message.starts_with("The search for a did not work: "), "{message}");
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
