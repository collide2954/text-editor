use std::fs;
use std::path::Path;
use std::sync::mpsc::{Sender, channel};
use std::thread;

use text_editor_plugin::{Package, sha256};
use text_editor_protocol::PluginVersion;

use crate::catalog::name;
use crate::releases::{Release, Source, Visit};
use crate::shelf::Shelf;

/// What the editor wants from its plugins. Only the first three contact GitHub.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PluginJob {
    /// Gets the newest version that fits this editor.
    Install {
        id: String,
    },
    /// Looks for newer versions of the active plugins.
    Look,
    Update(Release),
    /// Goes back to the version before.
    Restore {
        id: String,
    },
    /// Reads an active package for the host.
    Read([u8; 32]),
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
    /// What is newer than an active version, with that version.
    Newer {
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

/// A thread with the plugins on this computer.
#[derive(Debug)]
pub struct Plugins {
    jobs: Sender<PluginJob>,
}

impl Plugins {
    /// Starts the thread, and returns the plugins that are active now. The file has a package that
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
        let keeper = Keeper { source, shelf: Shelf::new(data), guest };
        let active = keeper.active().unwrap_or_else(|error| {
            tell(PluginNews::Failed(format!("No plugin is active, because of {error}")));
            keeper.guest.iter().map(|guest| guest.plugin.clone()).collect()
        });
        let (jobs, waiting) = channel();
        thread::spawn(move || {
            for job in waiting {
                tell(keeper.work(job).unwrap_or_else(PluginNews::Failed));
            }
        });
        (Self { jobs }, active)
    }

    pub fn send(&self, job: PluginJob) {
        let _ = self.jobs.send(job);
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

    fn work(&self, job: PluginJob) -> Result<PluginNews, String> {
        match job {
            PluginJob::Install { id } => {
                let failed = |error| {
                    format!(
                        "The {} plugin was not installed: {error}. Files still open as plain text.",
                        name(&id)
                    )
                };
                let message = self.install(&id).map_err(failed)?;
                self.tell_active(message)
            }
            PluginJob::Look => self
                .look()
                .map_err(|error| format!("The search for new versions did not work: {error}")),
            PluginJob::Update(release) => {
                let Release { id, version, .. } = &release;
                let failed = |error| format!("The {} plugin was not updated: {error}", name(id));
                self.not_guest(id).and_then(|()| self.get(&release)).map_err(failed)?;
                self.tell_active(format!(
                    "The {} plugin is {version} now. restore-plugin goes back.",
                    name(id)
                ))
            }
            PluginJob::Restore { id } => {
                let failed = |error| format!("The {} plugin stays as it is: {error}", name(&id));
                let version = self.not_guest(&id).and_then(|()| self.shelf.go_back(&id));
                let version = version.map_err(failed)?;
                self.tell_active(format!("The {} plugin is {version} again", name(&id)))
            }
            PluginJob::Read(hash) => self.read(&hash).map(PluginNews::Package),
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

    fn install(&self, id: &str) -> Result<String, String> {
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
            return Ok(format!("The {} plugin {version} was already installed", name(id)));
        }
        let (package, bytes) = visit.load(&release)?;
        self.shelf.add(&package, &bytes)?;
        let more = newest.misfit.map_or_default(|misfit| format!(". {misfit}"));
        Ok(format!("The {} plugin {version} is installed{more}", name(id)))
    }

    fn get(&self, release: &Release) -> Result<(), String> {
        let (package, bytes) = Visit::new(self.source).load(release)?;
        self.shelf.add(&package, &bytes)
    }

    fn look(&self) -> Result<PluginNews, String> {
        let mut active = self.shelf.active()?;
        active.retain(|plugin| self.not_guest(&plugin.id).is_ok());
        let mut releases = Vec::new();
        let mut misfits = Vec::new();
        if active.is_empty() {
            let message = "No plugin is installed".into();
            return Ok(PluginNews::Newer { releases, message });
        }
        let mut visit = Visit::new(self.source);
        visit.list()?;
        for PluginVersion { id, version, .. } in active {
            let newest = visit.newest(&id)?;
            misfits.extend(newest.misfit);
            let is_newer =
                |release: &Release| version.parse().is_ok_and(|version| release.version > version);
            if let Some(release) = newest.release.filter(is_newer) {
                releases.push((release, version));
            }
        }
        let message = match (releases.as_slice(), misfits.as_slice()) {
            ([], []) => "Every plugin is up to date".into(),
            (_, misfits) => misfits.join(". "),
        };
        Ok(PluginNews::Newer { releases, message })
    }

    fn read(&self, hash: &[u8; 32]) -> Result<Vec<u8>, String> {
        if let Some(guest) = self.guest.as_ref().filter(|guest| guest.plugin.sha256 == *hash) {
            return Ok(guest.bytes.clone());
        }
        let active = self.shelf.active()?;
        let plugin = active.iter().find(|plugin| plugin.sha256 == *hash);
        let plugin = plugin.ok_or("The host asked for a plugin that is not active")?;
        self.shelf.read(plugin).map_err(|error| {
            let id = &plugin.id;
            format!("The {} plugin does not work: {error}. install-plugin repairs it.", name(id))
        })
    }
}

#[cfg(test)]
mod tests {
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
        PluginJob::Install { id: "a".into() }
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
        assert_eq!(session.ask(PluginJob::Read(sha256(&bytes))), PluginNews::Package(bytes));
        assert_eq!(session.change(install()).1, "The a plugin 1.0.0 was already installed");
        let nothing = "Every plugin is up to date".into();
        let nothing = PluginNews::Newer { releases: Vec::new(), message: nothing };
        assert_eq!(session.ask(PluginJob::Look), nothing);

        session.server.release("a", "1.1.0", "1");
        session.server.release("a", "2.0.0", "2");
        let PluginNews::Newer { releases, message } = session.ask(PluginJob::Look) else {
            panic!("nothing is newer")
        };
        assert!(message.starts_with("a 2.0.0 needs"), "{message}");
        let [(release, old)] = releases.as_slice() else { panic!("{releases:?}") };
        assert_eq!((release.version.to_string().as_str(), old.as_str()), ("1.1.0", "1.0.0"));
        let (active, message) = session.change(PluginJob::Update(release.clone()));
        assert_eq!(active, ["a 1.1.0"]);
        assert_eq!(message, "The a plugin is 1.1.0 now. restore-plugin goes back.");
        let (active, message) = session.change(PluginJob::Restore { id: "a".into() });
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
        let nothing = PluginNews::Newer { releases: Vec::new(), message };
        assert_eq!(session.ask(PluginJob::Look), nothing);
        assert!(session.fail(PluginJob::Restore { id: "a".into() }).contains("is not installed"));
        assert!(session.server.heard.lock().unwrap().is_empty());
    }

    #[test]
    fn a_file_takes_the_place_of_a_plugin_for_one_session() {
        let bytes = plugin("a", "9.0.0").1;
        let session = Session::new(Server::start(), Some(&bytes));
        assert_eq!(session.active, ["a 9.0.0"]);
        assert_eq!(session.ask(PluginJob::Read(sha256(&bytes))), PluginNews::Package(bytes));
        for job in [install(), PluginJob::Restore { id: "a".into() }] {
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
        let read = PluginJob::Read(sha256(&bytes));
        assert!(session.fail(read.clone()).ends_with("install-plugin repairs it."));
        assert_eq!(session.change(install()).1, "The a plugin 1.0.0 is installed");
        assert_eq!(session.ask(read), PluginNews::Package(bytes));
    }
}
