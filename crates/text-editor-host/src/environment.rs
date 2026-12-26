use std::collections::BTreeMap;
use std::env;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

use tempfile::NamedTempFile;

/// The variables that name the active environment. Several at the same time can refer to different
/// environments, so a program gets only the one for its environment.
const VARIABLES: [&str; 3] = ["VIRTUAL_ENV", "CONDA_PREFIX", "CONDA_DEFAULT_ENV"];

/// The files and folders that mark a project with an environment, for a file without a plugin.
pub const MARKS: [&str; 5] = ["pixi.lock", "pixi.toml", ".venv", "pyproject.toml", ".git"];

/// A folder with packages and programs. An environment of Pixi or Conda can be without Python.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Environment {
    pub folder: PathBuf,
    kind: Kind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    /// An environment of `uv` or `venv`.
    Virtual,
    /// An environment of Pixi or Conda.
    Conda,
}

impl Environment {
    /// Returns the environment in a folder. This only reads files. Returns `None` for a virtual
    /// environment without its interpreter, also behind a broken link.
    pub fn read(folder: &Path) -> Option<Self> {
        let kind = if folder.join("pyvenv.cfg").is_file() {
            Kind::Virtual
        } else if folder.join("conda-meta").is_dir() {
            Kind::Conda
        } else {
            return None;
        };
        let environment = Self { folder: folder.to_owned(), kind };
        let is_whole = kind == Kind::Conda || environment.program("python").is_some();
        is_whole.then_some(environment)
    }

    /// Returns the environments in a folder of a project in order of priority. Pixi takes precedence
    /// over `.venv`.
    fn of_folder(folder: &Path) -> impl Iterator<Item = Self> {
        let folders = [pixi(folder), vec![folder.join(".venv")]].concat();
        folders.into_iter().filter_map(|folder| Self::read(&folder))
    }

    /// Returns the path of a program in the environment, or `None` if the environment does not have
    /// it.
    pub fn program(&self, name: &str) -> Option<PathBuf> {
        let file = file_name(name);
        self.folders().iter().map(|folder| folder.join(&file)).find(|path| path.is_file())
    }

    /// Returns the path of a program for a project. If the environment does not have the program, this
    /// returns the name, which the system finds in `PATH`.
    pub fn resolve(own: Option<&Self>, name: &str) -> PathBuf {
        own.and_then(|own| own.program(name)).unwrap_or_else(|| name.into())
    }

    /// Returns the path of a program for a project, or `None` if neither the environment nor `PATH` has
    /// it.
    pub fn find(own: Option<&Self>, name: &str) -> Option<PathBuf> {
        own.and_then(|own| own.program(name)).or_else(|| {
            let path = env::var_os("PATH")?;
            // A relative folder would be one of the project.
            let folders = env::split_paths(&path).filter(|folder| folder.is_absolute());
            folders.map(|folder| folder.join(file_name(name))).find(|path| is_program(path))
        })
    }

    /// Returns the folders with programs, which activation adds to `PATH`.
    pub fn folders(&self) -> Vec<PathBuf> {
        let folders: &[&str] = match self.kind {
            _ if cfg!(unix) => &["bin"],
            Kind::Virtual => &["Scripts"],
            Kind::Conda => {
                &["", "Library\\mingw-w64\\bin", "Library\\usr\\bin", "Library\\bin", "Scripts"]
            }
        };
        folders.iter().map(|folder| self.folder.join(folder)).collect()
    }

    /// Returns the variables that activate the environment for a program that would get this `PATH`.
    /// A variable without a value must be removed.
    pub fn activation(&self, path: &OsStr) -> Vec<(&'static str, Option<OsString>)> {
        let folder = Some(self.folder.as_os_str());
        let values = match self.kind {
            Kind::Virtual => [folder, None, None],
            Kind::Conda => [None, folder, self.folder.file_name()],
        };
        let own = VARIABLES.into_iter().zip(values.map(|value| value.map(OsStr::to_owned)));
        let folders = self.folders().into_iter().chain(env::split_paths(path));
        // The name of a folder can contain the separator, which `PATH` cannot represent.
        let path = env::join_paths(folders).ok().map(|path| ("PATH", Some(path)));
        own.chain(path).collect()
    }

    /// Activates the environment for a program that this process starts.
    pub fn activate(&self, command: &mut Command) {
        for (name, value) in self.activation(&env::var_os("PATH").unwrap_or_default()) {
            match value {
                Some(value) => command.env(name, value),
                None => command.env_remove(name),
            };
        }
    }
}

/// Returns the file name of a program.
fn file_name(name: &str) -> String {
    if cfg!(windows) { format!("{name}.exe") } else { name.to_owned() }
}

/// Whether the system can run a file. `PATH` can have a folder with other files.
fn is_program(path: &Path) -> bool {
    #[cfg(unix)]
    let can_run = |data: &fs::Metadata| {
        use std::os::unix::fs::PermissionsExt;
        data.permissions().mode() & 0o111 != 0
    };
    #[cfg(windows)]
    let can_run = |_: &fs::Metadata| true;
    fs::metadata(path).is_ok_and(|data| data.is_file() && can_run(&data))
}

/// Returns the folders of the Pixi environments in a folder with a manifest or a lock file of Pixi,
/// starting with the default one. The home folder also has a folder `.pixi/envs`, with the global
/// programs of Pixi.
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

/// The environment that the user has selected for each project. The file maps the root folder of
/// each project to the folder of its environment.
#[derive(Debug)]
pub struct Environments {
    file: PathBuf,
}

impl Environments {
    pub fn new(data: &Path) -> Self {
        Self { file: data.join("environments.json") }
    }

    /// Returns all environments for a project in order of priority, and whether the user has selected
    /// the first one. `root` is the root folder of the language servers, and `top` the folder that
    /// contains the whole project. The nearest folder takes precedence, and in each folder the
    /// selection. A selected environment that was deleted is left out.
    pub fn found(&self, root: &Path, top: &Path) -> (Vec<Environment>, bool) {
        let all = self.all();
        let chosen = |folder: &Path| Environment::read(Path::new(all.get(folder.to_str()?)?));
        let mut found: Vec<Environment> = Vec::new();
        let mut is_chosen = false;
        for folder in root.ancestors().take_while(|folder| folder.starts_with(top)) {
            let chosen = chosen(folder);
            is_chosen |= found.is_empty() && chosen.is_some();
            for environment in chosen.into_iter().chain(Environment::of_folder(folder)) {
                if !found.contains(&environment) {
                    found.push(environment);
                }
            }
        }
        (found, is_chosen)
    }

    /// Stores the environment for a project. `None` removes the entry, so that the project uses its
    /// first environment again.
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

    /// Reads the file. Each call reads it again, because another window can have changed it.
    fn all(&self) -> BTreeMap<String, String> {
        let bytes = fs::read(&self.file).unwrap_or_default();
        serde_json::from_slice(&bytes).unwrap_or_default()
    }
}

#[cfg(test)]
pub mod tests {
    use std::slice;

    use super::*;

    /// Creates an environment with an empty file as its interpreter.
    pub fn make(folder: &Path, is_virtual: bool) -> Environment {
        fs::create_dir_all(folder).unwrap();
        let kind = if is_virtual { Kind::Virtual } else { Kind::Conda };
        match kind {
            Kind::Virtual => fs::write(folder.join("pyvenv.cfg"), "").unwrap(),
            Kind::Conda => fs::create_dir(folder.join("conda-meta")).unwrap(),
        }
        let environment = Environment { folder: folder.to_owned(), kind };
        assert_eq!(Environment::read(folder).is_some(), !is_virtual);
        let python = if cfg!(windows) { "python.exe" } else { "python" };
        fs::create_dir_all(&environment.folders()[0]).unwrap();
        fs::write(environment.folders()[0].join(python), "").unwrap();
        environment
    }

    /// Returns the environments of a project without a selection.
    fn of_project(root: &Path, top: &Path) -> Vec<Environment> {
        let (found, is_chosen) = Environments::new(&root.join("no-data")).found(root, top);
        assert!(!is_chosen);
        found
    }

    #[test]
    fn an_environment_of_pixi_takes_precedence_over_venv() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        assert_eq!(of_project(root, root), []);
        let venv = make(&root.join(".venv"), true);
        let a = make(&root.join(".pixi/envs/a"), false);
        let default = make(&root.join(".pixi/envs/default"), false);
        fs::create_dir(root.join(".pixi/envs/b")).unwrap();
        assert_eq!(of_project(root, root), slice::from_ref(&venv));
        fs::write(root.join("pixi.lock"), "").unwrap();
        assert_eq!(of_project(root, root), [default, a, venv]);
    }

    #[test]
    fn only_a_virtual_environment_must_have_python() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        fs::write(root.join("pixi.toml"), "").unwrap();
        let venv = make(&root.join(".venv"), true);
        let default = make(&root.join(".pixi/envs/default"), false);
        for environment in [&venv, &default] {
            fs::remove_file(environment.program("python").unwrap()).unwrap();
        }
        assert_eq!(of_project(root, root), [default]);
    }

    #[test]
    fn the_selected_environment_is_the_first_one_until_it_is_deleted() {
        let folder = tempfile::tempdir().unwrap();
        let root = &folder.path().join("project");
        let data = folder.path().join("data");
        let environments = Environments::new(&data);
        let own = make(&root.join(".venv"), true);
        let other = make(&folder.path().join("other"), true);
        assert_eq!(environments.found(root, root), (vec![own.clone()], false));
        Environments::new(&data).choose(root, Some(&other)).unwrap();
        assert_eq!(environments.found(folder.path(), folder.path()), (vec![], false));
        assert_eq!(environments.found(root, root), (vec![other.clone(), own.clone()], true));
        fs::remove_file(other.program("python").unwrap()).unwrap();
        assert_eq!(environments.found(root, root), (vec![own.clone()], false));
        environments.choose(root, Some(&own)).unwrap();
        assert_eq!(environments.found(root, root), (vec![own.clone()], true));
        environments.choose(root, None).unwrap();
        assert_eq!(environments.found(root, root), (vec![own], false));
    }

    #[test]
    fn a_folder_inside_a_repository_uses_the_environments_above_it() {
        let folder = tempfile::tempdir().unwrap();
        let (top, root) = (folder.path().join("top"), folder.path().join("top/tools/a"));
        make(&folder.path().join(".venv"), true);
        fs::create_dir_all(&root).unwrap();
        let above = make(&top.join(".venv"), true);
        assert_eq!(of_project(&root, &root), []);
        assert_eq!(of_project(&root, &top), slice::from_ref(&above));
        let own = make(&root.join(".venv"), true);
        assert_eq!(of_project(&root, &top), [own, above]);
    }

    #[test]
    fn a_selection_applies_to_the_folders_below_that_have_no_environment() {
        let folder = tempfile::tempdir().unwrap();
        let (top, root) = (folder.path().join("top"), folder.path().join("top/tools/a"));
        fs::create_dir_all(&root).unwrap();
        let above = make(&top.join(".venv"), true);
        let other = make(&folder.path().join("other"), true);
        let environments = Environments::new(&folder.path().join("data"));
        environments.choose(&top, Some(&other)).unwrap();
        assert_eq!(environments.found(&root, &root), (vec![], false));
        let expected = vec![other.clone(), above.clone()];
        assert_eq!(environments.found(&root, &top), (expected, true));
        let own = make(&root.join(".venv"), true);
        assert_eq!(environments.found(&root, &top), (vec![own, other, above], false));
    }

    #[test]
    fn a_program_is_found_only_in_the_folders_for_programs() {
        let folder = tempfile::tempdir().unwrap();
        let environment = make(&folder.path().join("a"), true);
        assert_eq!(environment.program("ruff"), None);
        let file = if cfg!(windows) { "ruff.exe" } else { "ruff" };
        fs::write(environment.folder.join(file), "").unwrap();
        assert_eq!(environment.program("ruff"), None);
        let ruff = environment.folders()[0].join(file);
        fs::write(&ruff, "").unwrap();
        assert_eq!(environment.program("ruff"), Some(ruff.clone()));
        let resolve = |name| Environment::resolve(Some(&environment), name);
        assert_eq!((resolve("ruff"), resolve("ty")), (ruff, "ty".into()));
        assert_eq!(Environment::resolve(None, "ruff"), Path::new("ruff"));
    }

    #[test]
    fn the_variables_name_one_environment_only() {
        let folder = tempfile::tempdir().unwrap();
        let [a, b] = ["a", "b"].map(|name| folder.path().join(name));
        let (a, b) = (make(&a, true), make(&b, false));
        let old = env::join_paths([folder.path().join("bin")]).unwrap();
        let own = |environment: &Environment| Some(environment.folder.clone().into_os_string());
        let path = |environment: &Environment| {
            let folders = environment.folders().into_iter().chain([folder.path().join("bin")]);
            ("PATH", Some(env::join_paths(folders).unwrap()))
        };
        let expected = [
            ("VIRTUAL_ENV", own(&a)),
            ("CONDA_PREFIX", None),
            ("CONDA_DEFAULT_ENV", None),
            path(&a),
        ];
        assert_eq!(a.activation(&old), expected);
        let expected = [
            ("VIRTUAL_ENV", None),
            ("CONDA_PREFIX", own(&b)),
            ("CONDA_DEFAULT_ENV", Some("b".into())),
            path(&b),
        ];
        assert_eq!(b.activation(&old), expected);
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_that_path_cannot_have_leaves_it_as_it_is() {
        let folder = tempfile::tempdir().unwrap();
        let environment = make(&folder.path().join("a:b"), true);
        assert_eq!(environment.activation(OsStr::new("/bin")).len(), VARIABLES.len());
    }
}
