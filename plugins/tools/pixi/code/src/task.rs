use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;

use crate::{Environment, Project, System};

/// A task of the project in the environment that runs it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Task {
    pub name: String,
    pub environment: String,
    /// The command, or `None` for a task that only runs others.
    pub command: Option<String>,
    pub description: Option<String>,
    /// The names of the tasks that run before it.
    pub needs: Vec<String>,
    pub arguments: Vec<Argument>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Argument {
    pub name: String,
    /// An argument without a default value is required.
    pub default: Option<String>,
    /// The allowed values, or `None` if each value is allowed.
    pub choices: Option<Vec<String>>,
}

/// The output of `pixi task list --json` for one environment.
#[derive(Deserialize)]
struct Listed {
    environment: String,
    /// The tasks that belong to this environment only.
    #[serde(default)]
    tasks: Vec<Definition>,
    features: Vec<Feature>,
}

#[derive(Deserialize)]
struct Feature {
    name: String,
    tasks: Vec<Definition>,
}

#[derive(Clone, Deserialize)]
struct Definition {
    name: String,
    cmd: Option<String>,
    description: Option<String>,
    #[serde(default)]
    depends_on: Vec<Need>,
    args: Option<Vec<Argument>>,
    default_environment: Option<String>,
}

#[derive(Clone, Deserialize)]
struct Need {
    task_name: String,
}

impl Task {
    /// Returns the text for a row of a list. This is the description, else the command, else the
    /// names of the tasks before it.
    pub fn detail(&self) -> String {
        let text = self.description.as_ref().or(self.command.as_ref());
        text.cloned().unwrap_or_else(|| self.needs.join(", "))
    }

    /// Returns the command that runs the task, for a terminal in the folder of the project. A value
    /// can be missing for an argument with a default value.
    pub fn command(&self, values: &[String]) -> Result<Vec<String>, String> {
        let name = &self.name;
        for (index, Argument { name: argument, default, choices }) in
            self.arguments.iter().enumerate()
        {
            let Some(value) = values.get(index) else {
                if default.is_some() {
                    continue;
                }
                return Err(format!("the task {name} needs a value for {argument}"));
            };
            if let Some(choices) = choices
                && !choices.contains(value)
            {
                return Err(format!("{argument} can be {}", choices.join(", ")));
            }
        }
        if !self.arguments.is_empty() && values.len() > self.arguments.len() {
            return Err(format!("the task {name} has only {} arguments", self.arguments.len()));
        }
        // The environment is always there, since an active environment would be the default.
        let words = ["pixi", "run", "--environment", &self.environment, name];
        Ok(words.into_iter().chain(values.iter().map(String::as_str)).map(str::to_owned).collect())
    }
}

impl Project {
    /// Returns the tasks of the project in the order of their names. The tasks of the environment in
    /// use are first. A task that other environments define differently follows for each of them.
    pub async fn tasks(
        &self,
        environments: &[Environment],
        current: &str,
        system: &impl System,
    ) -> Result<Vec<Task>, String> {
        let listed: Vec<Listed> = self.json(&["task", "list", "--json"], system).await?;
        Ok(tasks(listed, environments, current))
    }
}

fn tasks(listed: Vec<Listed>, environments: &[Environment], current: &str) -> Vec<Task> {
    let mut tables: BTreeMap<String, Vec<Task>> = BTreeMap::new();
    for Listed { environment, tasks, features } in listed {
        let order = environments.iter().find(|other| other.name == environment);
        let rank = |name: &str| {
            order.and_then(|order| order.features.iter().position(|feature| feature == name))
        };
        let mut features = features;
        features.sort_by_key(|feature| rank(&feature.name).unwrap_or(usize::MAX));
        // The tasks of the environment itself take precedence, then the features in their order.
        let all = tasks.into_iter().chain(features.into_iter().flat_map(|feature| feature.tasks));
        let mut names = BTreeSet::new();
        let mut table: Vec<Task> = all
            .filter(|task| !task.name.starts_with('_') && names.insert(task.name.clone()))
            .map(|task| Task {
                name: task.name,
                // A task can name its environment, which applies if the user has selected none.
                environment: task
                    .default_environment
                    .filter(|_| environment == "default")
                    .unwrap_or_else(|| environment.clone()),
                command: task.cmd,
                description: task.description,
                needs: task.depends_on.into_iter().map(|need| need.task_name).collect(),
                arguments: task.args.unwrap_or_default(),
            })
            .collect();
        table.sort_by(|one, other| one.name.cmp(&other.name));
        tables.insert(environment, table);
    }
    let mut all = tables.remove(current).unwrap_or_default();
    let own = all.len();
    for environment in environments {
        for task in tables.remove(&environment.name).unwrap_or_default() {
            let is_same = |known: &Task| known.is_same(&task);
            if !all[..own].iter().any(is_same) {
                all.push(task);
            }
        }
    }
    all[own..].sort_by(|one, other| one.name.cmp(&other.name));
    all
}

impl Task {
    /// Whether two environments have the task from the same place.
    fn is_same(&self, other: &Self) -> bool {
        self.name == other.name
            && self.command == other.command
            && self.needs == other.needs
            && self.arguments == other.arguments
    }
}
