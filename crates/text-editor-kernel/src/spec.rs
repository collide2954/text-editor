use std::collections::BTreeMap;
use std::env;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

/// Stands in a command for the file that tells the kernel its ports and its key.
pub const CONNECTION_FILE: &str = "{connection_file}";

/// How a kernel is started.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Launch {
    /// The program and its arguments. `{connection_file}` stands for the file of the client.
    pub command: Vec<String>,
    pub folder: Option<PathBuf>,
    pub variables: BTreeMap<String, String>,
    /// The kernel wants a message in the place of a signal when its code must stop.
    pub takes_interrupt_message: bool,
}

/// Finds out how to start the kernel that a document names.
///
/// Without a name it is `ipykernel` in the Python of the project.
pub fn find(name: Option<&str>, python: &Path, places: &[PathBuf]) -> Result<Launch, String> {
    let python = python.display().to_string();
    let Some(name) = name.filter(|&name| name != "python3") else {
        let words = ["-m", "ipykernel_launcher", "-f", CONNECTION_FILE].map(str::to_owned);
        let command = std::iter::once(python).chain(words).collect();
        return Ok(Launch { command, ..Launch::default() });
    };
    let mut found = places.iter().filter_map(|place| folder(&place.join("kernels"), name));
    let folder = found.next().ok_or_else(|| format!("there is no kernel with the name {name}"))?;
    let file = folder.join("kernel.json");
    read(&file, &python).map_err(|error| format!("{}: {error}", file.display()))
}

/// Jupyter does not tell small from capital letters in the name of a kernel.
fn folder(place: &Path, name: &str) -> Option<PathBuf> {
    let mut folders = fs::read_dir(place).ok()?.filter_map(Result::ok);
    let folder = folders.find(|folder| {
        folder.file_name().to_str().is_some_and(|own| own.eq_ignore_ascii_case(name))
    })?;
    folder.path().join("kernel.json").is_file().then(|| folder.path())
}

fn read(file: &Path, python: &str) -> Result<Launch, String> {
    let text = fs::read_to_string(file).map_err(|error| error.to_string())?;
    let spec: Value = serde_json::from_str(&text).map_err(|error| error.to_string())?;
    let words = spec["argv"].as_array().into_iter().flatten().filter_map(Value::as_str);
    let mut command: Vec<String> = words.map(str::to_owned).collect();
    let program = command.first_mut().ok_or("no command")?;
    if matches!(program.as_str(), "python" | "python3") {
        python.clone_into(program);
    }
    let variables = spec["env"].as_object().into_iter().flatten();
    let variables =
        variables.filter_map(|(name, value)| Some((name.clone(), value.as_str()?.to_owned())));
    Ok(Launch {
        command,
        folder: None,
        variables: variables.collect(),
        takes_interrupt_message: spec["interrupt_mode"] == "message",
    })
}

/// The folders in which Jupyter looks for kernels, in its order.
pub fn places(python: &Path) -> Vec<PathBuf> {
    all_places(python, |name| env::var_os(name).filter(|value| !value.is_empty()))
}

fn all_places(python: &Path, variable: impl Fn(&str) -> Option<OsString>) -> Vec<PathBuf> {
    let path = |name| variable(name).map(PathBuf::from);
    let mut places: Vec<PathBuf> =
        variable("JUPYTER_PATH").iter().flat_map(env::split_paths).collect();
    // An environment has its programs in `bin`, and on Windows in `Scripts` or at its top.
    let programs = python.parent();
    let is_top =
        programs.is_some_and(|folder| !folder.ends_with("bin") && !folder.ends_with("Scripts"));
    let environment = if is_top { programs } else { programs.and_then(Path::parent) };
    let environment = environment.map(|folder| folder.join("share").join("jupyter"));
    let own = path("JUPYTER_DATA_DIR").or_else(|| {
        if cfg!(windows) {
            return Some(path("APPDATA")?.join("jupyter"));
        }
        let data = path("XDG_DATA_HOME").or_else(|| Some(path("HOME")?.join(".local/share")));
        Some(data?.join("jupyter"))
    });
    places.extend(environment);
    places.extend(own);
    if cfg!(windows) {
        places.extend(path("PROGRAMDATA").map(|folder| folder.join("jupyter")));
    } else {
        places.extend(["/usr/local/share/jupyter", "/usr/share/jupyter"].map(PathBuf::from));
    }
    places
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn the_places_have_the_order_of_jupyter() {
        let variable = |name: &str| match name {
            "JUPYTER_PATH" => Some("/a:/b".into()),
            "HOME" => Some("/home/me".into()),
            _ => None,
        };
        let places = all_places(Path::new("/project/.venv/bin/python"), variable);
        let all = [
            "/a",
            "/b",
            "/project/.venv/share/jupyter",
            "/home/me/.local/share/jupyter",
            "/usr/local/share/jupyter",
            "/usr/share/jupyter",
        ];
        assert_eq!(places, all.map(PathBuf::from));
    }
}
