use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs;
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};

use tempfile::NamedTempFile;

/// The variables that name an environment. A program can believe the wrong one, so the others go.
const VARIABLES: [&str; 3] = ["VIRTUAL_ENV", "CONDA_PREFIX", "CONDA_DEFAULT_ENV"];

/// A folder with a Python and its packages.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Environment {
    pub folder: PathBuf,
    kind: Kind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    /// One of `uv` or `venv`.
    Virtual,
    /// One of Pixi or Conda.
    Conda,
}

impl Environment {
    /// The environment in a folder. One without a Python, or with a link to one that is gone, is none.
    pub fn read(folder: &Path) -> Option<Self> {
        let kind = if folder.join("pyvenv.cfg").is_file() {
            Kind::Virtual
        } else if folder.join("conda-meta").is_dir() {
            Kind::Conda
        } else {
            return None;
        };
        let environment = Self { folder: folder.to_owned(), kind };
        environment.python().is_file().then_some(environment)
    }

    /// The environments of a project, with the one that counts first. The nearest folder counts most,
    /// and in each folder Pixi counts more than `.venv`.
    fn of_project(root: &Path) -> Vec<Self> {
        let end = root.ancestors().position(|folder| folder.join(".git").exists());
        let folders = root.ancestors().take(end.unwrap_or_default() + 1);
        folders
            .flat_map(|folder| [pixi(folder), vec![folder.join(".venv")]].concat())
            .filter_map(|folder| Self::read(&folder))
            .collect()
    }

    pub fn python(&self) -> PathBuf {
        self.folder.join(match self.kind {
            _ if cfg!(unix) => "bin/python",
            Kind::Virtual => "Scripts\\python.exe",
            Kind::Conda => "python.exe",
        })
    }

    /// The folders with its programs.
    pub fn programs(&self) -> Vec<PathBuf> {
        let folders: &[&str] = match self.kind {
            _ if cfg!(unix) => &["bin"],
            Kind::Virtual => &["Scripts"],
            Kind::Conda => {
                &["", "Library\\mingw-w64\\bin", "Library\\usr\\bin", "Library\\bin", "Scripts"]
            }
        };
        folders.iter().map(|folder| self.folder.join(folder)).collect()
    }

    /// The variables that tell a program about it. The ones without a value have to go.
    pub fn variables(&self) -> [(&'static str, Option<&OsStr>); 3] {
        let folder = Some(self.folder.as_os_str());
        let values = match self.kind {
            Kind::Virtual => [folder, None, None],
            Kind::Conda => [None, folder, self.folder.file_name()],
        };
        std::array::from_fn(|at| (VARIABLES[at], values[at]))
    }
}

/// The folders of the Pixi environments beside a manifest or a lock file of Pixi, with the default
/// one first. The home folder has a similar folder for the programs of all projects.
fn pixi(folder: &Path) -> Vec<PathBuf> {
    if !["pixi.toml", "pixi.lock"].iter().any(|name| folder.join(name).is_file()) {
        return Vec::new();
    }
    let entries = fs::read_dir(folder.join(".pixi").join("envs"));
    let mut folders: Vec<_> =
        entries.into_iter().flatten().flatten().map(|entry| entry.path()).collect();
    folders.sort_by_key(|folder| (!folder.ends_with("default"), folder.clone()));
    folders
}

/// What the user has chosen for each project, in a file.
#[derive(Debug)]
pub struct Environments {
    file: PathBuf,
}

impl Environments {
    pub fn new(data: &Path) -> Self {
        Self { file: data.join("environments.json") }
    }

    /// The environment that the user has chosen for a project, unless it is gone.
    pub fn chosen(&self, root: &Path) -> Option<Environment> {
        Environment::read(Path::new(self.all().get(root.to_str()?)?))
    }

    /// All environments for a project, with the one that counts first. Without any, the programs of
    /// the path count.
    pub fn found(&self, root: &Path) -> Vec<Environment> {
        let chosen = self.chosen(root);
        let mut others = Environment::of_project(root);
        others.retain(|other| Some(other) != chosen.as_ref());
        chosen.into_iter().chain(others).collect()
    }

    /// Takes an environment for a project from now on, or again the first one that it has.
    pub fn choose(&self, root: &Path, choice: Option<&Environment>) -> io::Result<()> {
        let text = |path: &Path| path.to_str().map(str::to_owned).ok_or(ErrorKind::InvalidFilename);
        let mut all = self.all();
        match choice {
            Some(choice) => all.insert(text(root)?, text(&choice.folder)?),
            None => all.remove(&text(root)?),
        };
        let folder = self.file.parent().ok_or(ErrorKind::InvalidInput)?;
        fs::create_dir_all(folder)?;
        let mut new = NamedTempFile::new_in(folder)?;
        new.write_all(&serde_json::to_vec_pretty(&all)?)?;
        new.persist(&self.file)?;
        Ok(())
    }

    /// The chosen folder of each project. Another window can have written the file.
    fn all(&self) -> BTreeMap<String, String> {
        let bytes = fs::read(&self.file).unwrap_or_default();
        serde_json::from_slice(&bytes).unwrap_or_default()
    }
}

#[cfg(test)]
pub mod tests {
    use std::slice;

    use super::*;

    /// Makes an environment with a file in the place of its Python.
    pub fn make(folder: &Path, is_virtual: bool) -> Environment {
        fs::create_dir_all(folder).unwrap();
        let kind = if is_virtual { Kind::Virtual } else { Kind::Conda };
        match kind {
            Kind::Virtual => fs::write(folder.join("pyvenv.cfg"), "").unwrap(),
            Kind::Conda => fs::create_dir(folder.join("conda-meta")).unwrap(),
        }
        let environment = Environment { folder: folder.to_owned(), kind };
        assert_eq!(Environment::read(folder), None);
        fs::create_dir_all(environment.python().parent().unwrap()).unwrap();
        fs::write(environment.python(), "").unwrap();
        environment
    }

    #[test]
    fn pixi_counts_before_venv() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        assert_eq!(Environment::of_project(root), []);
        let venv = make(&root.join(".venv"), true);
        let a = make(&root.join(".pixi/envs/a"), false);
        let default = make(&root.join(".pixi/envs/default"), false);
        fs::create_dir(root.join(".pixi/envs/b")).unwrap();
        assert_eq!(Environment::of_project(root), slice::from_ref(&venv));
        fs::write(root.join("pixi.lock"), "").unwrap();
        assert_eq!(Environment::of_project(root), [default.clone(), a.clone(), venv]);
        fs::remove_file(default.python()).unwrap();
        assert_eq!(Environment::of_project(root)[0], a);
    }

    #[test]
    fn a_choice_counts_first_until_it_is_gone() {
        let folder = tempfile::tempdir().unwrap();
        let root = &folder.path().join("project");
        let data = folder.path().join("data");
        let environments = Environments::new(&data);
        let own = make(&root.join(".venv"), true);
        let other = make(&folder.path().join("other"), false);
        assert_eq!(
            (environments.chosen(root), environments.found(root)),
            (None, vec![own.clone()])
        );
        Environments::new(&data).choose(root, Some(&other)).unwrap();
        assert_eq!(environments.chosen(root), Some(other.clone()));
        assert_eq!(environments.chosen(folder.path()), None);
        assert_eq!(environments.found(root), [other.clone(), own.clone()]);
        fs::remove_file(other.python()).unwrap();
        assert_eq!(
            (environments.chosen(root), environments.found(root)),
            (None, vec![own.clone()])
        );
        environments.choose(root, Some(&own)).unwrap();
        assert_eq!(environments.chosen(root), Some(own.clone()));
        environments.choose(root, None).unwrap();
        assert_eq!((environments.chosen(root), environments.found(root)), (None, vec![own]));
    }

    #[test]
    fn an_environment_above_the_project_counts_inside_the_same_repository() {
        let folder = tempfile::tempdir().unwrap();
        let (top, root) = (folder.path().join("top"), folder.path().join("top/tools/a"));
        make(&folder.path().join(".venv"), true);
        fs::create_dir_all(&root).unwrap();
        let above = make(&top.join(".venv"), true);
        assert_eq!(Environment::of_project(&root), []);
        fs::create_dir(top.join(".git")).unwrap();
        assert_eq!(Environment::of_project(&root), slice::from_ref(&above));
        let own = make(&root.join(".venv"), true);
        assert_eq!(Environment::of_project(&root), [own, above]);
    }

    #[test]
    fn a_program_hears_of_one_environment_only() {
        let folder = tempfile::tempdir().unwrap();
        let [a, b] = ["a", "b"].map(|name| folder.path().join(name));
        let expected = [
            ("VIRTUAL_ENV", Some(a.as_os_str())),
            ("CONDA_PREFIX", None),
            ("CONDA_DEFAULT_ENV", None),
        ];
        assert_eq!(make(&a, true).variables(), expected);
        let expected = [
            ("VIRTUAL_ENV", None),
            ("CONDA_PREFIX", Some(b.as_os_str())),
            ("CONDA_DEFAULT_ENV", Some(OsStr::new("b"))),
        ];
        assert_eq!(make(&b, false).variables(), expected);
    }
}
