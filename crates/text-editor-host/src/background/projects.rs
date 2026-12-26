//! The projects in which the user has run a command of the plugin. The plugin can read their files and
//! run its programs there, as long as the user trusts them.

use std::fs::{self, File};
use std::io::{self, ErrorKind, Read};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use text_editor_interface::{Call, LARGEST_FILE, Outcome, Problem, Project};
use text_editor_protocol::Project as Trust;

use super::services::wrong;
use crate::environment::Environment;
use crate::trusted::Trusted;

pub struct Projects {
    trusted: Trusted,
    known: Mutex<Vec<Project>>,
}

impl Projects {
    pub fn new(data: &Path) -> Self {
        Self { trusted: Trusted::new(data), known: Mutex::default() }
    }

    /// Adds the project of a command. It can have another environment than before.
    pub fn add(&self, project: Project) {
        let mut known = self.known.lock().unwrap_or_else(PoisonError::into_inner);
        known.retain(|other| other.folder != project.folder);
        known.push(project);
    }

    pub fn answer(&self, call: &Call) -> Result<Outcome, Problem> {
        match call {
            Call::ReadFile { path } => self.read(path).map(Outcome::Content),
            Call::ListFolder { path } => self.list(path).map(Outcome::Names),
            _ => return wrong(),
        }
        .map_err(Problem::Failed)
    }

    /// Returns the full path of a folder, and the environment of its project.
    pub fn folder(&self, path: &str) -> Result<(PathBuf, Option<Environment>), String> {
        let (folder, project) = self.find(path)?;
        let environment = project.environment.as_deref().map(Path::new);
        Ok((folder, environment.and_then(Environment::read)))
    }

    /// Returns the full path of a file or folder, and its project. No link leads out of a project.
    fn find(&self, path: &str) -> Result<(PathBuf, Project), String> {
        let known = self.known.lock().unwrap_or_else(PoisonError::into_inner);
        let project_of = |path: &Path| known.iter().find(|own| path.starts_with(&own.folder));
        let outside = || format!("{path} is not in the project");
        let path = Path::new(path);
        let found = dunce::canonicalize(path).map_err(|error| {
            // The plugin must not learn whether a file outside exists.
            let above = path.ancestors().find_map(|folder| dunce::canonicalize(folder).ok());
            match above.as_deref().and_then(project_of) {
                Some(_) => explain(path, &error),
                None => outside(),
            }
        })?;
        let project = project_of(&found).ok_or_else(outside)?.clone();
        let folder = if found.is_dir() { Some(&*found) } else { found.parent() };
        let folder = folder.unwrap_or(&found).to_string_lossy().into_owned();
        if !self.trusted.covers(&Trust { folder, has_subfolders: false }) {
            return Err(format!("The project of {} is not trusted", path.display()));
        }
        Ok((found, project))
    }

    fn read(&self, path: &str) -> Result<Vec<u8>, String> {
        let (path, _) = self.find(path)?;
        // To open a pipe or a device could block.
        if !path.is_file() {
            return Err(format!("{} is not a file", path.display()));
        }
        let mut content = Vec::new();
        let limit = LARGEST_FILE as u64 + 1;
        File::open(&path)
            .and_then(|file| file.take(limit).read_to_end(&mut content))
            .map_err(|error| explain(&path, &error))?;
        if content.len() > LARGEST_FILE {
            return Err(format!("{} is too large", path.display()));
        }
        Ok(content)
    }

    /// Returns the names in a folder. A name that is not Unicode is left out.
    fn list(&self, path: &str) -> Result<Vec<String>, String> {
        let (path, _) = self.find(path)?;
        let entries = fs::read_dir(&path).map_err(|error| explain(&path, &error))?;
        let mut names: Vec<_> =
            entries.flatten().filter_map(|entry| entry.file_name().into_string().ok()).collect();
        names.sort_unstable();
        Ok(names)
    }
}

fn explain(path: &Path, error: &io::Error) -> String {
    match error.kind() {
        ErrorKind::NotFound => format!("{} does not exist", path.display()),
        _ => format!("{} cannot be read: {error}", path.display()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A trusted project with a file, next to a file outside.
    fn place() -> (Projects, tempfile::TempDir, PathBuf) {
        let place = tempfile::tempdir().unwrap();
        let top = dunce::canonicalize(place.path()).unwrap();
        fs::create_dir_all(top.join("project/src")).unwrap();
        fs::write(top.join("project/a.toml"), "a").unwrap();
        fs::write(top.join("other.toml"), "other").unwrap();
        let projects = Projects::new(&top.join("data"));
        (projects, place, top.join("project"))
    }

    fn project(folder: &Path) -> Project {
        let folder = folder.to_str().unwrap().to_owned();
        Project { path: folder.clone(), folder, environment: None }
    }

    fn trust(projects: &Projects, folder: &Path, has_subfolders: bool) {
        let folder = folder.to_str().unwrap().to_owned();
        projects.trusted.add(&Trust { folder, has_subfolders }).unwrap();
    }

    fn read(projects: &Projects, path: &Path) -> Result<Vec<u8>, String> {
        projects.read(path.to_str().unwrap())
    }

    #[test]
    fn a_plugin_reads_only_the_projects_of_its_commands() {
        let (projects, _place, folder) = place();
        trust(&projects, folder.parent().unwrap(), true);
        let file = folder.join("a.toml");
        assert!(read(&projects, &file).unwrap_err().ends_with("is not in the project"));
        projects.add(project(&folder));
        assert_eq!(read(&projects, &file).unwrap(), b"a");
        assert_eq!(projects.list(folder.to_str().unwrap()).unwrap(), ["a.toml", "src"]);

        for outside in ["../other.toml", "../missing", "src/../../other.toml", ".."] {
            let error = read(&projects, &folder.join(outside)).unwrap_err();
            assert!(error.ends_with("is not in the project"), "{outside}: {error}");
        }
        assert!(projects.read("a.toml").unwrap_err().ends_with("is not in the project"));
        assert!(read(&projects, &folder.join("b")).unwrap_err().ends_with("does not exist"));
        assert!(read(&projects, &folder.join("src")).unwrap_err().ends_with("is not a file"));
    }

    #[cfg(unix)]
    #[test]
    fn a_link_does_not_lead_out_of_the_project() {
        use std::os::unix::fs::symlink;

        let (projects, _place, folder) = place();
        trust(&projects, folder.parent().unwrap(), true);
        projects.add(project(&folder));
        symlink("../other.toml", folder.join("link.toml")).unwrap();
        symlink("..", folder.join("up")).unwrap();
        symlink("a.toml", folder.join("own.toml")).unwrap();
        assert!(read(&projects, &folder.join("link.toml")).is_err());
        assert!(read(&projects, &folder.join("up/other.toml")).is_err());
        assert!(projects.list(folder.join("up").to_str().unwrap()).is_err());
        assert_eq!(read(&projects, &folder.join("own.toml")).unwrap(), b"a");
    }

    #[test]
    fn a_project_is_closed_as_soon_as_the_user_no_longer_trusts_it() {
        let (projects, _place, folder) = place();
        projects.add(project(&folder));
        let file = folder.join("a.toml");
        assert!(read(&projects, &file).unwrap_err().ends_with("is not trusted"));
        trust(&projects, &folder, false);
        assert_eq!(read(&projects, &file).unwrap(), b"a");
        let inner = folder.join("src");
        fs::write(inner.join("b"), "b").unwrap();
        assert!(read(&projects, &inner.join("b")).unwrap_err().ends_with("is not trusted"));
        fs::remove_file(folder.parent().unwrap().join("data/trusted")).unwrap();
        assert!(read(&projects, &file).unwrap_err().ends_with("is not trusted"));
    }

    #[test]
    fn a_large_file_is_refused() {
        let (projects, _place, folder) = place();
        trust(&projects, &folder, true);
        projects.add(project(&folder));
        let file = folder.join("large");
        fs::write(&file, vec![b'a'; LARGEST_FILE]).unwrap();
        assert_eq!(read(&projects, &file).unwrap().len(), LARGEST_FILE);
        fs::write(&file, vec![b'a'; LARGEST_FILE + 1]).unwrap();
        assert!(read(&projects, &file).unwrap_err().ends_with("is too large"));
    }
}
