//! The offer to add the package of the kernel to the environment of a project. The user sees the exact
//! command before it runs.

use text_editor_interface::{Calls, Program, Project, path};

use crate::job::python;
use crate::kernel::PACKAGE;

const FIND: &str = include_str!("offer.py");

/// Returns the command that adds the package, or `None` if it would change the Python of the system.
pub async fn find(calls: &Calls, document: &str, project: &Project) -> Option<Program> {
    let folder = path::parent(document)?;
    let environment = project.environment.as_deref().unwrap_or_default();
    let words = [PACKAGE, folder, &project.folder, environment];
    let output = python(calls, folder, FIND, &words).await.ok()?.output;
    let (words, folder): (Vec<String>, String) = serde_json::from_slice(&output).ok()?;
    let (name, arguments) = words.split_first()?;
    Some(Program { name: name.clone(), arguments: arguments.to_vec(), folder })
}

/// Returns the question before the command runs. `pip` changes the environment, and the other programs
/// also change the files of the project.
pub fn question(program: &Program, project: &Project) -> String {
    let words = [&program.name].into_iter().chain(&program.arguments);
    let quoted = |word: &String| {
        if word.contains(char::is_whitespace) { format!("\"{word}\"") } else { word.clone() }
    };
    let command = words.map(quoted).collect::<Vec<_>>().join(" ");
    let environment = project.environment.as_deref().filter(|_| program.name == "python");
    let place = path::name(environment.unwrap_or(&program.folder));
    format!("Python does not have {PACKAGE}. Run {command} in {place}?")
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    use super::*;

    const SYSTEM: &str = if cfg!(windows) { "python" } else { "python3" };

    /// Creates a virtual environment, and returns its Python.
    fn environment(folder: &Path) -> PathBuf {
        let mut command = Command::new(SYSTEM);
        command.args(["-I", "-m", "venv", "--without-pip"]).arg(folder);
        assert!(command.status().unwrap().success());
        folder.join(if cfg!(windows) { "Scripts/python.exe" } else { "bin/python" })
    }

    /// Returns the command and its folder for a file in `project/notes`.
    fn find(python: &Path, project: &Path, environment: &str) -> Option<(String, PathBuf)> {
        let folder = project.join("notes");
        let mut command = Command::new(python);
        command.args(["-I", "-X", "utf8", "-c", FIND, PACKAGE]).arg(folder).arg(project);
        let output = command.arg(environment).output().unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        let found: Option<(Vec<String>, PathBuf)> = serde_json::from_slice(&output.stdout).unwrap();
        found.map(|(words, folder)| (words.join(" "), folder))
    }

    #[test]
    fn the_command_is_the_one_of_the_project() {
        let folder = tempfile::tempdir().unwrap();
        let project = folder.path().join("project");
        let notes = project.join("notes");
        fs::create_dir_all(&notes).unwrap();
        let (own, other) = (project.join(".venv"), folder.path().join("other"));
        let (own_python, other_python) = (environment(&own), environment(&other));
        let (own, other) = (own.to_str().unwrap(), other.to_str().unwrap());
        let find = |python: &Path, environment| find(python, &project, environment);
        let pip = Some(("python -m pip install ipykernel".to_owned(), notes.clone()));

        // A lock file above the project belongs to another one.
        fs::write(folder.path().join("uv.lock"), "").unwrap();
        assert_eq!(find(&own_python, own), pip);
        assert_eq!(find(&other_python, other), pip);
        // The Python of the system stays as it is, also for an environment without Python.
        assert_eq!(find(Path::new(SYSTEM), ""), None);
        assert_eq!(find(Path::new(SYSTEM), own), None);
        assert_eq!(find(&other_python, ""), None);

        let settings = format!("{own}/pyvenv.cfg");
        let text = fs::read_to_string(&settings).unwrap();
        fs::write(&settings, text + "uv = 0.9\n").unwrap();
        let inner = Path::new("..").join(".venv").display().to_string();
        let expected = format!("uv pip install --python {inner} ipykernel");
        let (command, place) = find(&own_python, own).unwrap();
        assert_eq!((command, place), (expected, notes.clone()));

        for (file, content, expected) in [
            ("poetry.lock", "", "poetry add --group dev ipykernel"),
            ("uv.lock", "", "uv add --dev ipykernel"),
            ("pyproject.toml", "[tool.pixi.workspace]\n", "pixi add ipykernel"),
        ] {
            fs::write(project.join(file), content).unwrap();
            let expected = Some((expected.to_owned(), project.clone()));
            assert_eq!(find(&own_python, own), expected);
            assert_eq!(find(Path::new(SYSTEM), ""), expected, "the program creates one");
            // The user can select an environment that does not belong to the project.
            assert_eq!(find(&other_python, other), pip);
        }
        // A repository inside the project is another project.
        fs::create_dir(notes.join(".git")).unwrap();
        assert_eq!(find(Path::new(SYSTEM), ""), None);
    }

    #[test]
    fn the_question_has_the_exact_command() {
        let project = Project {
            folder: "/a/work".into(),
            path: "/a/work/b.qmd".into(),
            environment: Some("/a/work/.venv".into()),
        };
        let ask = |name: &str, words: &[&str]| {
            let arguments = words.iter().map(|&word| word.to_owned()).collect();
            question(&Program { name: name.into(), arguments, folder: "/a/work".into() }, &project)
        };
        assert_eq!(
            ask("python", &["-m", "pip", "install", "ipykernel"]),
            "Python does not have ipykernel. Run python -m pip install ipykernel in .venv?"
        );
        assert_eq!(
            ask("uv", &["pip", "install", "--python", "my env", "ipykernel"]),
            "Python does not have ipykernel. Run uv pip install --python \"my env\" ipykernel in work?"
        );
    }
}
