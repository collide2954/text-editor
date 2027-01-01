use std::env;
use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

use text_editor_protocol::Project;

use crate::allowed::append;
use crate::files::from_home;

const WITH_SUBFOLDERS: &str = "with subfolders: ";
const WITHOUT_SUBFOLDERS: &str = "without subfolders: ";

/// The folders that the user has trusted. The file has one folder on each line. Each check reads it
/// again, so that a removed line takes effect at once.
#[derive(Clone, Debug)]
pub struct Trusted {
    file: PathBuf,
}

impl Trusted {
    pub fn new(folder: &Path) -> Self {
        Self { file: folder.join("trusted") }
    }

    /// Whether the user has trusted a project, or a folder that contains it.
    pub fn covers(&self, project: &Project) -> bool {
        let folder = Path::new(&project.folder);
        let text = fs::read_to_string(&self.file).unwrap_or_default();
        text.lines().any(|line| {
            if let Some(known) = line.strip_prefix(WITH_SUBFOLDERS).map(Path::new) {
                // Every path starts with an empty one.
                return known.is_absolute() && folder.starts_with(known);
            }
            let known = line.strip_prefix(WITHOUT_SUBFOLDERS);
            !project.has_subfolders && known.is_some_and(|known| folder == Path::new(known))
        })
    }

    /// Adds a folder, and returns its full path.
    pub fn add(&self, project: &Project) -> io::Result<String> {
        let named = |error: io::Error| {
            let name = &project.folder;
            let text = match error.kind() {
                ErrorKind::NotFound | ErrorKind::NotADirectory => format!("{name} is not a folder"),
                _ => format!("{name}: {error}"),
            };
            io::Error::new(error.kind(), text)
        };
        let folder = dunce::canonicalize(from_home(&project.folder)).map_err(named)?;
        if !folder.is_dir() {
            return Err(named(ErrorKind::NotADirectory.into()));
        }
        let folder = folder.to_str().filter(|folder| !folder.contains(char::is_control));
        // A line break in the name could add another folder to the file.
        let folder = folder.ok_or_else(|| {
            let error = "The name of the folder has a character that the list cannot store";
            io::Error::new(ErrorKind::InvalidFilename, error)
        })?;
        let project = Project { folder: folder.to_owned(), ..*project };
        if !self.covers(&project) {
            let scope = if project.has_subfolders { WITH_SUBFOLDERS } else { WITHOUT_SUBFOLDERS };
            append(&self.file, &format!("{scope}{folder}"))?;
        }
        Ok(project.folder)
    }
}

/// Returns the project of a folder, which starts at the nearest folder with a `.git`. Without one,
/// the folder is a project if it has one of the build files in `names`.
///
/// The home folder is never a project with its subfolders, because a repository with the settings
/// of the user would then include every downloaded folder.
pub fn project(folder: &Path, names: &[String]) -> Project {
    let mut parents = folder.ancestors();
    let repository =
        parents.find(|folder| folder.join(".git").exists()).filter(|folder| !has_home(folder));
    let top = repository.unwrap_or(folder);
    let has_subfolders = repository.is_some() || has_any(folder, names) && !has_home(folder);
    Project { folder: top.to_string_lossy().into_owned(), has_subfolders }
}

/// Returns the project of a Git repository with this top folder.
pub fn repository(top: &Path) -> io::Result<Project> {
    let top = dunce::canonicalize(top)?;
    let has_subfolders = !has_home(&top);
    Ok(Project { folder: top.to_string_lossy().into_owned(), has_subfolders })
}

/// Whether the folder directly contains a folder with a build file, and has none itself. A language
/// server can load such a project for a file next to it.
pub fn has_inner_projects(folder: &Path, names: &[String]) -> bool {
    let folders = fs::read_dir(folder).into_iter().flatten().flatten();
    !has_any(folder, names) && folders.into_iter().any(|inner| has_any(&inner.path(), names))
}

/// Whether the folder has a file or folder with one of these names.
pub fn has_any(folder: &Path, names: &[String]) -> bool {
    names.iter().any(|name| folder.join(name).exists())
}

/// Whether this is the home folder of the user, or contains it.
pub fn has_home(folder: &Path) -> bool {
    let home = env::home_dir().and_then(|home| dunce::canonicalize(home).ok());
    home.is_some_and(|home| home.starts_with(folder))
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;

    fn at(folder: &Path, has_subfolders: bool) -> Project {
        Project { folder: folder.to_str().unwrap().to_owned(), has_subfolders }
    }

    /// A list, and a folder with these subfolders.
    fn place(names: &[&str]) -> (Trusted, TempDir, PathBuf) {
        let place = tempfile::tempdir().unwrap();
        let top = dunce::canonicalize(place.path()).unwrap();
        for name in names {
            fs::create_dir_all(top.join(name)).unwrap();
        }
        (Trusted::new(&top.join("data")), place, top)
    }

    #[test]
    fn a_trusted_project_includes_its_subfolders_and_no_other_folder() {
        let (trusted, _place, top) = place(&["a/b", "ab"]);
        assert!(!trusted.covers(&at(&top.join("a"), true)));
        let typed = top.join("a/b/..");
        assert_eq!(trusted.add(&at(&typed, true)).unwrap(), top.join("a").to_str().unwrap());
        for has_subfolders in [true, false] {
            assert!(trusted.covers(&at(&top.join("a"), has_subfolders)));
            assert!(trusted.covers(&at(&top.join("a/b"), has_subfolders)));
            assert!(!trusted.covers(&at(&top.join("ab"), has_subfolders)));
            assert!(!trusted.covers(&at(&top, has_subfolders)));
        }
    }

    #[test]
    fn a_trusted_folder_of_loose_files_does_not_include_a_project() {
        let (trusted, _place, top) = place(&["a/b"]);
        trusted.add(&at(&top.join("a"), false)).unwrap();
        assert!(trusted.covers(&at(&top.join("a"), false)));
        assert!(!trusted.covers(&at(&top.join("a"), true)));
        assert!(!trusted.covers(&at(&top.join("a/b"), false)));
    }

    #[test]
    fn a_folder_stays_in_the_list_once_until_the_user_removes_its_line() {
        let (trusted, _place, top) = place(&["a", "b"]);
        let (one, two) = (at(&top.join("a"), true), at(&top.join("b"), true));
        for project in [&one, &one, &two, &two] {
            trusted.add(project).unwrap();
        }
        let file = top.join("data/trusted");
        let text = fs::read_to_string(&file).unwrap();
        assert_eq!(text.lines().count(), 2);
        // An editor can leave out the last line break.
        fs::write(&file, text.lines().next().unwrap()).unwrap();
        assert!(trusted.covers(&one) && !trusted.covers(&two));
        trusted.add(&two).unwrap();
        assert!(trusted.covers(&one) && trusted.covers(&two));
    }

    #[test]
    fn a_damaged_line_trusts_nothing() {
        let (trusted, _place, top) = place(&["a", "data"]);
        for line in ["with subfolders: ", "with subfolders: a", "with subfolders:", "/", ""] {
            fs::write(top.join("data/trusted"), format!("{line}\n")).unwrap();
            assert!(!trusted.covers(&at(&top.join("a"), true)), "{line:?}");
            assert!(!trusted.covers(&at(&top.join("a"), false)), "{line:?}");
        }
    }

    #[test]
    fn only_a_folder_that_is_there_can_be_trusted() {
        let (trusted, _place, top) = place(&[]);
        fs::write(top.join("file"), "").unwrap();
        for name in ["missing", "file"] {
            let folder = at(&top.join(name), true);
            let error = trusted.add(&folder).unwrap_err().to_string();
            assert_eq!(error, format!("{} is not a folder", folder.folder));
        }
        assert!(!top.join("data").exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_line_break_in_a_name_cannot_add_a_folder() {
        let (trusted, _place, top) = place(&["a\nwith subfolders: ", "b\r"]);
        for name in ["a\nwith subfolders: ", "b\r"] {
            trusted.add(&at(&top.join(name), true)).unwrap_err();
        }
        assert!(!top.join("data").exists());
    }

    #[test]
    fn a_project_starts_at_its_repository_or_at_its_build_file() {
        let (_, _place, top) = place(&["a/.git", "a/b/c", "a/linked", "d/e", "f"]);
        for name in ["a/b/build", "d/build"] {
            fs::write(top.join(name), "").unwrap();
        }
        // In a linked worktree, `.git` is a file.
        fs::write(top.join("a/linked/.git"), "").unwrap();
        let names = ["build".to_owned()];
        for (folder, expected, has_subfolders) in [
            ("a", "a", true),
            ("a/b", "a", true),
            ("a/b/c", "a", true),
            ("a/linked", "a/linked", true),
            ("d", "d", true),
            ("d/e", "d/e", false),
            ("f", "f", false),
        ] {
            let expected = at(&top.join(expected), has_subfolders);
            assert_eq!(project(&top.join(folder), &names), expected, "{folder}");
        }
    }

    #[test]
    fn the_home_folder_is_no_project_with_its_subfolders() {
        let home = dunce::canonicalize(env::home_dir().unwrap()).unwrap();
        assert!(has_home(&home) && has_home(home.parent().unwrap()));
        assert!(!has_home(&home.join("a")));
        let names = [".".to_owned()];
        assert_eq!(project(&home, &names), at(&home, false));
    }

    #[test]
    fn inner_projects_are_found_next_to_a_loose_file() {
        let (_, _place, top) = place(&["a/b", "c/d/e"]);
        for name in ["a/b/build", "c/d/e/build"] {
            fs::write(top.join(name), "").unwrap();
        }
        let names = ["build".to_owned()];
        let found = ["", "a", "a/b", "c", "c/d"]
            .map(|folder| has_inner_projects(&top.join(folder), &names));
        assert_eq!(found, [false, true, false, false, true]);
    }
}
