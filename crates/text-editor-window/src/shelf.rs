use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use text_editor_plugin::{Package, Version, file_name, hex, sha256, unhex};
use text_editor_protocol::PluginVersion;

type Result<T> = std::result::Result<T, String>;
type Entries = BTreeMap<String, Entry>;

/// The plugins on this computer: a file for each package, and one that names the active versions.
/// Old packages stay, so that the user can go back.
#[derive(Clone, Debug)]
pub struct Shelf {
    folder: PathBuf,
}

/// The active version of a plugin.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Entry {
    version: Version,
    sha256: String,
}

impl Shelf {
    pub fn new(data: &Path) -> Self {
        Self { folder: data.join("plugins") }
    }

    pub fn active(&self) -> Result<Vec<PluginVersion>> {
        let entries = self.entries()?.into_iter().map(|(id, Entry { version, sha256 })| {
            let sha256 = unhex(&sha256).ok_or_else(|| format!("the checksum of {id} is broken"))?;
            Ok(PluginVersion { id, version: version.to_string(), sha256 })
        });
        entries.collect()
    }

    /// The package of a version, which is active in this window or was.
    pub fn read(&self, plugin: &PluginVersion) -> Result<Vec<u8>> {
        let name = format!("{}-{}.tar.gz", plugin.id, plugin.version);
        let bytes =
            fs::read(self.folder.join(&name)).map_err(|error| format!("{name}: {error}"))?;
        if sha256(&bytes) == plugin.sha256 { Ok(bytes) } else { Err(format!("{name} is damaged")) }
    }

    /// Keeps a package and makes its version the active one.
    pub fn add(&self, package: &Package, bytes: &[u8]) -> Result<()> {
        let manifest = &package.manifest;
        let name = file_name(&manifest.id, &manifest.version);
        self.write(&name, bytes).map_err(|error| format!("{name}: {error}"))?;
        self.activate(&manifest.id, &manifest.version, bytes)
    }

    /// Goes back to the newest version before this one, and says which one it is. Another window
    /// can have made a different one active.
    pub fn go_back(&self, from: &PluginVersion) -> Result<Version> {
        let id = &from.id;
        if !self.entries()?.contains_key(id) {
            return Err("it is not installed".into());
        }
        let from: Version = from.version.parse().map_err(|_| "its version makes no sense")?;
        let mut versions = self.versions(id).map_err(|error| error.to_string())?;
        versions.retain(|version| *version < from);
        versions.sort();
        for version in versions.into_iter().rev() {
            let Ok(bytes) = fs::read(self.folder.join(file_name(id, &version))) else { continue };
            let Ok(package) = Package::read(&bytes) else { continue };
            if package.manifest.id == *id && package.manifest.version == version {
                self.activate(id, &version, &bytes)?;
                return Ok(version);
            }
        }
        Err("this computer has no older version".into())
    }

    fn versions(&self, id: &str) -> io::Result<Vec<Version>> {
        let names = fs::read_dir(&self.folder)?.map(|entry| Ok(entry?.file_name()));
        let names: io::Result<Vec<_>> = names.collect();
        let version = |name: &str| {
            let version = name.strip_prefix(id)?.strip_prefix('-')?.strip_suffix(".tar.gz")?;
            Version::parse(version).ok()
        };
        Ok(names?.iter().filter_map(|name| version(name.to_str()?)).collect())
    }

    fn activate(&self, id: &str, version: &Version, bytes: &[u8]) -> Result<()> {
        let explain = |error: io::Error| format!("the list of plugins: {error}");
        // Another window can change the list at the same time.
        let lock = File::create(self.folder.join("lock")).map_err(explain)?;
        lock.lock().map_err(explain)?;
        // A list that is broken starts again, and the packages are still there.
        let mut entries = self.entries().unwrap_or_default();
        let entry = Entry { version: version.clone(), sha256: hex(&sha256(bytes)) };
        entries.insert(id.to_owned(), entry);
        let text = toml::to_string(&entries).map_err(|error| error.to_string())?;
        self.write(LIST, text.as_bytes()).map_err(explain)
    }

    fn entries(&self) -> Result<Entries> {
        let text = match fs::read_to_string(self.folder.join(LIST)) {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Entries::new()),
            Err(error) => return Err(format!("the list of plugins: {error}")),
        };
        toml::from_str(&text).map_err(|error| format!("the list of plugins: {}", error.message()))
    }

    /// Writes a new file and puts it in its place, so a crash leaves the old one or the new one.
    fn write(&self, name: &str, bytes: &[u8]) -> io::Result<()> {
        fs::create_dir_all(&self.folder)?;
        let mut new = tempfile::Builder::new().prefix(".new-").tempfile_in(&self.folder)?;
        new.write_all(bytes)?;
        new.as_file().sync_all()?;
        new.persist(self.folder.join(name)).map_err(|error| error.error)?;
        Ok(())
    }
}

const LIST: &str = "active.toml";

#[cfg(test)]
pub mod tests {
    use text_editor_plugin::pack;

    use super::*;

    /// A plugin with only a manifest.
    pub fn plugin(id: &str, version: &str) -> (Package, Vec<u8>) {
        let manifest = format!(
            "id = '{id}'\nname = 'A'\nversion = '{version}'\ninterface = '1'\nextensions = ['a']\n"
        );
        pack(&[("plugin.toml".to_owned(), manifest.into_bytes())].into()).unwrap()
    }

    fn versions(shelf: &Shelf) -> Vec<String> {
        let active = shelf.active().unwrap().into_iter();
        active.map(|plugin| format!("{} {}", plugin.id, plugin.version)).collect()
    }

    #[test]
    fn a_plugin_stays_on_the_shelf() {
        let data = tempfile::tempdir().unwrap();
        let shelf = Shelf::new(data.path());
        assert_eq!(shelf.active().unwrap(), []);
        let (package, bytes) = plugin("a", "1.0.0");
        shelf.add(&package, &bytes).unwrap();
        let (package, other) = plugin("a-b", "2.0.0");
        shelf.add(&package, &other).unwrap();
        let shelf = Shelf::new(data.path());
        assert_eq!(versions(&shelf), ["a 1.0.0", "a-b 2.0.0"]);
        assert_eq!(shelf.read(&shelf.active().unwrap()[0]).unwrap(), bytes);
        let names = fs::read_dir(data.path().join("plugins")).unwrap();
        let mut names: Vec<_> = names.map(|entry| entry.unwrap().file_name()).collect();
        names.sort();
        assert_eq!(names, ["a-1.0.0.tar.gz", "a-b-2.0.0.tar.gz", "active.toml", "lock"]);
    }

    #[test]
    fn the_version_before_comes_back() {
        let data = tempfile::tempdir().unwrap();
        let shelf = Shelf::new(data.path());
        let go_back = |from: &str| {
            let (id, version) = ("a".into(), from.into());
            shelf.go_back(&PluginVersion { id, version, sha256: [0; 32] })
        };
        assert_eq!(go_back("1.0.0").unwrap_err(), "it is not installed");
        for version in ["1.10.0", "1.9.0", "1.11.0", "1.12.0"] {
            let (package, bytes) = plugin("a", version);
            shelf.add(&package, &bytes).unwrap();
        }
        fs::write(data.path().join("plugins/a-1.11.0.tar.gz"), "damaged").unwrap();
        assert_eq!(go_back("1.12.0").unwrap(), Version::new(1, 10, 0));
        assert_eq!(versions(&shelf), ["a 1.10.0"]);
        assert!(shelf.read(&shelf.active().unwrap()[0]).is_ok());
        assert_eq!(go_back("1.10.0").unwrap(), Version::new(1, 9, 0));
        assert_eq!(go_back("1.9.0").unwrap_err(), "this computer has no older version");
    }

    #[test]
    fn a_damaged_file_is_named() {
        let data = tempfile::tempdir().unwrap();
        let shelf = Shelf::new(data.path());
        let (package, bytes) = plugin("a", "1.0.0");
        shelf.add(&package, &bytes).unwrap();
        fs::write(data.path().join("plugins/a-1.0.0.tar.gz"), "damaged").unwrap();
        let error = shelf.read(&shelf.active().unwrap()[0]).unwrap_err();
        assert_eq!(error, "a-1.0.0.tar.gz is damaged");
        fs::write(data.path().join("plugins/active.toml"), "a = 1").unwrap();
        assert!(shelf.active().unwrap_err().starts_with("the list of plugins: "));
        shelf.add(&package, &bytes).unwrap();
        assert_eq!(versions(&shelf), ["a 1.0.0"]);
    }
}
