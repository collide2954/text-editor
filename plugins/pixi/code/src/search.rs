use crate::{Project, System, project};

/// The most packages that a search returns. The complete list for a short name has several thousand
/// and is over 100 MB in the JSON format.
const MOST: &str = "50";
/// A search for one letter takes several seconds.
const SHORTEST: usize = 2;

/// A Conda package in the channels of the project.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub name: String,
    /// The newest version.
    pub version: String,
}

impl Project {
    /// Returns the packages in the channels of the project whose names start with `typed`. Pixi
    /// cannot search for the packages of Python.
    pub async fn search(&self, typed: &str, system: &impl System) -> Result<Vec<Found>, String> {
        let is_name = |letter: char| letter.is_ascii_alphanumeric() || "-_.".contains(letter);
        if typed.len() < SHORTEST || typed.starts_with('-') || !typed.chars().all(is_name) {
            return Ok(Vec::new());
        }
        let pattern = format!("{typed}*");
        let arguments = ["search", &pattern, "--limit-packages", MOST, "--limit", "1"];
        let output = system.run(&project::call(self.folder(), &arguments)).await?;
        if output.is_success {
            Ok(read(&output.output))
        } else if output.errors.contains("no packages found") {
            Ok(Vec::new())
        } else {
            Err(project::failure(&output))
        }
    }
}

/// Reads the output of `pixi search` for a pattern, or for a pattern with a single result, which has
/// another form.
fn read(output: &str) -> Vec<Found> {
    let mut found: Vec<Found> = Vec::new();
    let mut name = None;
    for line in output.lines() {
        let words: Vec<&str> = line.split_whitespace().collect();
        match words[..] {
            [own, count, "version)" | "versions)"] if count.starts_with('(') => name = Some(own),
            ["Name", own] => name = Some(own),
            ["Version", version] => push(&mut found, name.take(), version),
            [version, _, ..] if line.starts_with(' ') => push(&mut found, name.take(), version),
            _ => {}
        }
    }
    found
}

fn push(found: &mut Vec<Found>, name: Option<&str>, version: &str) {
    let version = version.to_owned();
    found.extend(name.map(|name| Found { name: name.to_owned(), version }));
}
