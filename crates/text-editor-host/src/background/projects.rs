//! The projects in which the user has run a command of the plugin, and the folders that the user has
//! selected for it. The plugin can read the files in both. It can also run its programs in a project, as
//! long as the user trusts it.

use std::fs::{self, File};
use std::io::{self, ErrorKind, Read};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use text_editor_interface::text::moves_text;
use text_editor_interface::{Call, LARGEST_FILE, Outcome, Problem, Project};
use text_editor_protocol::Project as Trust;

use super::files::read as read_part;
use super::services::wrong;
use crate::allowed::Allowed;
use crate::environment::Environment;
use crate::files::from_home;
use crate::trusted::{Trusted, has_home};

pub struct Projects {
    trusted: Trusted,
    known: Mutex<Vec<Project>>,
    allowed: Allowed,
    /// The name under which the approvals of the plugin are stored.
    holder: String,
}

impl Projects {
    pub fn new(data: &Path, holder: &str) -> Self {
        let (trusted, allowed) = (Trusted::new(data), Allowed::new(data));
        Self { trusted, known: Mutex::default(), allowed, holder: holder.to_owned() }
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
            Call::ReadPart { path, start, length } => {
                self.part(path, *start, *length).map(Outcome::Content)
            }
            _ => return wrong(),
        }
        .map_err(Problem::Failed)
    }

    /// Allows the plugin to read a folder that the user has selected, and returns its full path. The
    /// path can start with `~` for the home folder.
    pub fn add_folder(&self, path: &str) -> Result<String, String> {
        let folder = dunce::canonicalize(from_home(path)).map_err(|error| match error.kind() {
            ErrorKind::NotFound => "The folder does not exist".to_owned(),
            _ => format!("The folder cannot be read: {error}"),
        })?;
        if !folder.is_dir() {
            return Err("This is not a folder".into());
        }
        // The home folder contains the keys and the settings of the user.
        if has_home(&folder) {
            return Err("A plugin cannot read the whole home folder. Select a folder in it".into());
        }
        // A line break in the name could add another folder to the list.
        let name = folder.to_str().filter(|name| !name.contains(moves_text));
        let name =
            name.ok_or("The name of the folder has a character that the list cannot store")?;
        let added = self.allowed.add_folder(&self.holder, name);
        added.map_err(|error| format!("The folder was not added: {error}"))?;
        Ok(name.to_owned())
    }

    /// Returns the full path of a file or folder that the plugin can read. No link leads out of its
    /// project or of the folder that the user has selected.
    fn readable(&self, path: &str) -> Result<PathBuf, String> {
        let folders = self.allowed.folders(&self.holder);
        let is_inside = |path: &Path| folders.iter().any(|folder| path.starts_with(folder));
        let typed = Path::new(path);
        match dunce::canonicalize(typed) {
            Ok(found) if is_inside(&found) => return Ok(found),
            Err(error) => {
                let above = typed.ancestors().find_map(|folder| dunce::canonicalize(folder).ok());
                if above.is_some_and(|above| is_inside(&above)) {
                    return Err(explain(typed, &error));
                }
            }
            Ok(_) => {}
        }
        self.find(path).map(|(found, _)| found)
    }

    /// Returns the full path of a folder, and the environment of its project.
    pub fn folder(&self, path: &str) -> Result<(PathBuf, Option<Environment>), String> {
        let (folder, project) = self.find(path)?;
        let environment = project.environment.as_deref().map(Path::new);
        Ok((folder, environment.and_then(Environment::read)))
    }

    /// Checks whether the window can open a file for the plugin. The file is in a project, or its folder
    /// is there and the file is missing. A link without a target is not a missing file.
    pub fn check_document(&self, path: &str) -> Result<(), String> {
        let is_missing =
            matches!(fs::symlink_metadata(path), Err(error) if error.kind() == ErrorKind::NotFound);
        let folder = Path::new(path).parent().and_then(Path::to_str).filter(|_| is_missing);
        let (found, _) = self.find(folder.unwrap_or(path))?;
        if folder.is_none() && !found.is_file() {
            return Err(format!("{path} is not a file"));
        }
        Ok(())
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

    /// Opens a file for reading, and returns it with its full path.
    fn open(&self, path: &str) -> Result<(PathBuf, File), String> {
        let path = self.readable(path)?;
        // To open a pipe or a device could block.
        if !path.is_file() {
            return Err(format!("{} is not a file", path.display()));
        }
        let file = File::open(&path).map_err(|error| explain(&path, &error))?;
        Ok((path, file))
    }

    fn part(&self, path: &str, start: u64, length: u32) -> Result<Vec<u8>, String> {
        let (path, mut file) = self.open(path)?;
        read_part(&mut file, start, length).map_err(|error| explain(&path, &error))
    }

    fn read(&self, path: &str) -> Result<Vec<u8>, String> {
        let (path, file) = self.open(path)?;
        let mut content = Vec::new();
        let limit = LARGEST_FILE as u64 + 1;
        file.take(limit).read_to_end(&mut content).map_err(|error| explain(&path, &error))?;
        if content.len() > LARGEST_FILE {
            return Err(format!("{} is too large", path.display()));
        }
        Ok(content)
    }

    /// Returns the names in a folder. A name that is not Unicode is left out.
    fn list(&self, path: &str) -> Result<Vec<String>, String> {
        let path = self.readable(path)?;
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
        let projects = Projects::new(&top.join("data"), "tool");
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

    #[cfg(unix)]
    #[test]
    fn a_link_does_not_lead_out_of_a_selected_folder() {
        use std::os::unix::fs::symlink;

        let (projects, _place, folder) = place();
        projects.add_folder(folder.to_str().unwrap()).unwrap();
        symlink("../other.toml", folder.join("link.toml")).unwrap();
        symlink("..", folder.join("up")).unwrap();
        symlink("a.toml", folder.join("own.toml")).unwrap();
        for name in ["link.toml", "up/other.toml"] {
            let path = folder.join(name).to_str().unwrap().to_owned();
            projects.part(&path, 0, 9).unwrap_err();
        }
        assert!(projects.list(folder.join("up").to_str().unwrap()).is_err());
        assert_eq!(read(&projects, &folder.join("own.toml")).unwrap(), b"a");
        // The folder can be a link itself, and then the plugin can read its target.
        let link = folder.parent().unwrap().join("link");
        symlink("project", &link).unwrap();
        assert_eq!(projects.add_folder(link.to_str().unwrap()).unwrap(), folder.to_str().unwrap());
        for name in ["a\nother: folder: ", "b\r", "c\u{202e}"] {
            let folder = folder.join(name);
            fs::create_dir(&folder).unwrap();
            projects.add_folder(folder.to_str().unwrap()).unwrap_err();
        }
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
    fn only_a_file_of_a_trusted_project_opens_in_the_window() {
        let (projects, _place, folder) = place();
        let check =
            |name: &str| projects.check_document(folder.join(name).to_str().unwrap()).is_ok();
        projects.add_folder(folder.to_str().unwrap()).unwrap();
        assert!(!check("a.toml"), "the plugin can only read a selected folder");
        projects.add(project(&folder));
        assert!(!check("a.toml") && !check("new.toml"));
        trust(&projects, &folder, true);
        assert!(check("a.toml") && check("new.toml") && check("src/new.toml"));
        for name in ["../other.toml", "../new.toml", "missing/new.toml", "src", "", ".."] {
            assert!(!check(name), "{name}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_link_does_not_open_a_file_outside() {
        let (projects, _place, folder) = place();
        projects.add(project(&folder));
        trust(&projects, folder.parent().unwrap(), true);
        for (target, name) in [("../other.toml", "link"), ("../new.toml", "broken"), ("..", "up")] {
            std::os::unix::fs::symlink(target, folder.join(name)).unwrap();
        }
        for name in ["link", "broken", "up/other.toml", "up/new.toml"] {
            projects.check_document(folder.join(name).to_str().unwrap()).unwrap_err();
        }
    }

    #[test]
    fn a_plugin_reads_a_selected_folder_until_its_line_is_gone() {
        let (projects, _place, folder) = place();
        let text = |path: &Path| path.to_str().unwrap().to_owned();
        let file = folder.join("a.toml");
        assert!(read(&projects, &file).is_err());
        let typed = text(&folder.join("src/.."));
        assert_eq!(projects.add_folder(&typed).unwrap(), text(&folder));
        assert_eq!(read(&projects, &file).unwrap(), b"a");
        assert_eq!(projects.list(&text(&folder)).unwrap(), ["a.toml", "src"]);
        assert!(read(&projects, &folder.join("b")).unwrap_err().ends_with("does not exist"));
        for outside in ["../other.toml", "../missing", "src/../../other.toml", ".."] {
            let error = read(&projects, &folder.join(outside)).unwrap_err();
            assert!(error.ends_with("is not in the project"), "{outside}: {error}");
        }
        assert!(projects.folder(&text(&folder)).is_err(), "no program runs there");

        let data = folder.parent().unwrap().join("data");
        assert_eq!(read(&Projects::new(&data, "tool"), &file).unwrap(), b"a", "a later session");
        assert!(read(&Projects::new(&data, "other"), &file).is_err());
        projects.allowed.forget("tool").unwrap();
        assert!(read(&projects, &file).is_err());
    }

    #[test]
    fn a_part_of_a_large_file_is_read_at_any_position() {
        let (projects, _place, folder) = place();
        projects.add_folder(folder.to_str().unwrap()).unwrap();
        let file = folder.join("large");
        let size = LARGEST_FILE as u64 + 10;
        fs::write(&file, [&vec![b'a'; LARGEST_FILE][..], b"0123456789"].concat()).unwrap();
        let part = |start, length| {
            let path = file.to_str().unwrap().to_owned();
            match projects.answer(&Call::ReadPart { path, start, length }) {
                Ok(Outcome::Content(content)) => content,
                other => panic!("{other:?}"),
            }
        };
        assert_eq!(part(size - 10, 4), b"0123");
        assert_eq!(part(size - 2, 4), b"89");
        assert_eq!(part(size, 4), b"");
        assert_eq!(part(1 << 40, 4), b"");
        assert_eq!(part(0, u32::MAX).len(), text_editor_interface::LARGEST_PART);
        assert!(read(&projects, &file).unwrap_err().ends_with("is too large"));
    }

    #[test]
    fn a_folder_with_the_home_folder_cannot_be_selected() {
        let (projects, _place, folder) = place();
        let home = std::env::home_dir().unwrap();
        let around = home.parent().unwrap().to_str().unwrap();
        for path in ["~", around, folder.join("a.toml").to_str().unwrap(), "missing"] {
            projects.add_folder(path).unwrap_err();
        }
        assert!(!folder.parent().unwrap().join("data").exists());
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
