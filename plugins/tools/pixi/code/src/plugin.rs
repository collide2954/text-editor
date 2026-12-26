//! The commands of the plugin. Each one asks its questions, reads the output of `pixi`, and starts
//! every change in the terminal, where the user sees its progress and can stop it.

mod packages;

use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::pin::Pin;
use std::time::Duration;

use text_editor_interface::{
    Answer, Call as EditorCall, Calls, Choice, Form, FromPlugin, Outcome, Program, Project as At,
    Questions, ToPlugin, path,
};
use tokio::select;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};
use tokio::time::sleep;

use crate::{
    Argument, Call, Change, Dependency, Environment, Group, Manifest, Output, Package, Plan,
    Project, Source, State, System, install, update,
};
use packages::Packages;

const PIXI: &str = "pixi";
/// The feature that every environment has.
const DEFAULT: &str = "default";
/// The time without a new letter before a search starts.
const PAUSE: Duration = Duration::from_millis(150);
/// The end of a row for a package that the search cannot find.
const FROM_PYPI: &str = " from PyPI";
const ALL_PACKAGES: &str = "all packages";
const NO_PACKAGE: &str = "The cursor is not at a package";
/// The file with the projects whose environments Pixi can install.
const AGREED: &str = "installs.json";

/// Runs the plugin until the editor closes the connection. A new command replaces the one that still
/// waits for `pixi` or for an answer.
pub async fn run(mut messages: UnboundedReceiver<ToPlugin>, editor: UnboundedSender<FromPlugin>) {
    let desk = Desk {
        calls: Calls::new(editor.clone()),
        questions: Questions::new(editor.clone()),
        editor,
        packages: RefCell::default(),
        width: Cell::new(80),
    };
    let mut work: Option<Pin<Box<dyn Future<Output = ()> + '_>>> = None;
    loop {
        let message = select! {
            biased;
            message = messages.recv() => message,
            () = async { if let Some(work) = &mut work { work.await } }, if work.is_some() => {
                work = None;
                continue;
            }
        };
        let Some(message) = message else { return };
        let message = desk.calls.receive(message);
        let Some(message) = message.and_then(|message| desk.questions.receive(message)) else {
            continue;
        };
        match message {
            ToPlugin::RunIn { command, project } => {
                work = Some(Box::pin(desk.execute(command, project, None)));
            }
            // The user is in the list of packages.
            ToPlugin::Run { command, place } => {
                let packages = desk.packages.borrow();
                let item = place.and_then(|place| place.item);
                work = packages.as_ref().map(|packages| {
                    let package = item.and_then(|item| packages.package(item)).cloned();
                    Box::pin(desk.execute(command, packages.at.clone(), package)) as Pin<Box<_>>
                });
            }
            ToPlugin::Closed { .. } => drop(desk.packages.take()),
            // Another window has none of the views.
            ToPlugin::Attached { width, .. } => {
                desk.width.set(width.into());
                if let Some(packages) = desk.packages.borrow_mut().as_mut() {
                    desk.tell(packages.show_again(width.into()));
                }
            }
            ToPlugin::Resized { width } => {
                desk.width.set(width.into());
                if let Some(packages) = desk.packages.borrow_mut().as_mut() {
                    desk.tell(packages.draw(width.into()));
                }
            }
            _ => {}
        }
    }
}

/// The connection to the editor, and the state of the plugin.
struct Desk {
    calls: Calls,
    questions: Questions,
    editor: UnboundedSender<FromPlugin>,
    /// The list of packages, while its view is open.
    packages: RefCell<Option<Packages>>,
    /// The width of the window in cells.
    width: Cell<usize>,
}

impl System for Desk {
    async fn read(&self, file: &str) -> Option<String> {
        match self.calls.call(EditorCall::ReadFile { path: file.to_owned() }).await {
            Ok(Outcome::Content(content)) => String::from_utf8(content).ok(),
            _ => None,
        }
    }

    async fn names(&self, folder: &str) -> Vec<String> {
        match self.calls.call(EditorCall::ListFolder { path: folder.to_owned() }).await {
            Ok(Outcome::Names(names)) => names,
            _ => Vec::new(),
        }
    }

    async fn run(&self, call: &Call) -> Result<Output, String> {
        let Call { arguments, folder, variables } = call.clone();
        let program = Program { name: PIXI.into(), arguments, folder };
        let printed = self.calls.run(program, variables).await?;
        Ok(Output {
            is_success: printed.code == Some(0),
            output: String::from_utf8_lossy(&printed.output).into_owned(),
            errors: String::from_utf8_lossy(&printed.errors).into_owned(),
        })
    }
}

impl Desk {
    fn say(&self, text: String) {
        let _ = self.editor.send(FromPlugin::Say(text));
    }

    fn tell(&self, messages: Vec<FromPlugin>) {
        for message in messages {
            let _ = self.editor.send(message);
        }
    }

    /// Runs a command, and shows the reason if it fails. `package` is the one at the cursor.
    async fn execute(&self, command: String, at: At, package: Option<Package>) {
        let result = match Project::of(&at.path, self).await {
            Some(project) => self.follow(&command, at, &project, package).await,
            None => Err(format!("No Pixi project contains {}", path::name(&at.path))),
        };
        if let Err(reason) = result {
            self.say(reason);
        }
    }

    /// Runs a command of the manifest. If the user cancels a question, the command ends without a
    /// message.
    async fn follow(
        &self,
        command: &str,
        at: At,
        project: &Project,
        package: Option<Package>,
    ) -> Result<(), String> {
        let mut environments = project.environments(self).await?;
        environments.retain(|environment| environment.is_supported);
        // The environment in use is first in each list.
        environments.sort_by_key(|own| Some(&own.folder) != at.environment.as_ref());
        if environments.is_empty() {
            return Err(format!("No environment of {} is for this computer", project.name()));
        }
        match command {
            "pixi-run" => self.run_task(project, &environments).await,
            "pixi-install" => self.install(project, &environments).await,
            "pixi-add" => self.add(project, &environments).await,
            "pixi-remove" => self.remove(project, &environments[0]).await,
            "pixi-update" => self.update(project, &environments[0]).await,
            "pixi-packages" => self.list_packages(project, at, &environments).await,
            "pixi-refresh" => self.refresh(project, self.listed(&environments)?).await,
            "pixi-update-package" => {
                let Package { name, .. } = package.ok_or(NO_PACKAGE)?;
                self.start(project, self.listed(&environments)?, update(&[name])).await
            }
            "pixi-remove-package" => {
                let package = package.ok_or(NO_PACKAGE)?;
                self.remove_package(project, self.listed(&environments)?, &package).await
            }
            _ => Ok(()),
        }
    }

    async fn run_task(
        &self,
        project: &Project,
        environments: &[Environment],
    ) -> Result<(), String> {
        let tasks = project.tasks(environments, &environments[0].name, self).await?;
        if tasks.is_empty() {
            return Err(format!("{} does not define a task", project.name()));
        }
        let rows = tasks.iter().map(|task| Row {
            name: &task.name,
            place: format!("in {}", task.environment),
            detail: if environments.len() > 1 { task.environment.clone() } else { String::new() },
            help: task.detail(),
        });
        let Some(index) = self.choose_row("Run task: ", rows).await else { return Ok(()) };
        let task = &tasks[index];
        let Some(values) = self.values(&task.arguments).await else { return Ok(()) };
        let environment = environments.iter().find(|own| own.name == task.environment);
        self.start(project, environment.unwrap_or(&environments[0]), task.command(&values)?).await
    }

    /// Asks the user for the arguments of a task.
    async fn values(&self, arguments: &[Argument]) -> Option<Vec<String>> {
        let mut values = Vec::new();
        for Argument { name, default, choices } in arguments {
            let label = format!("{name}: ");
            let form = if let Some(choices) = choices {
                let mut choices: Vec<Choice> = choices.iter().map(|one| choice(one)).collect();
                choices.sort_by_key(|one| Some(&one.name) != default.as_ref());
                Form::Choice { choices }
            } else {
                Form::Text { initial: default.clone().unwrap_or_default() }
            };
            let Some(Answer::Text(value)) = self.questions.ask(label, form).await else {
                return None;
            };
            values.push(value);
        }
        Some(values)
    }

    async fn install(&self, project: &Project, environments: &[Environment]) -> Result<(), String> {
        let mut states = Vec::new();
        for environment in environments {
            states.push(project.contents(environment, self).await?.state);
        }
        let rows = environments.iter().zip(&states).map(|(environment, state)| Row {
            name: &environment.name,
            place: String::new(),
            detail: describe(*state).into(),
            help: environment.features.join(", "),
        });
        let index = match environments {
            [_] => Some(0),
            _ => self.choose_row("Install environment: ", rows).await,
        };
        let Some(index) = index else { return Ok(()) };
        let name = &environments[index].name;
        if states[index] == State::Installed {
            self.say(format!("The environment {name} of {} is up to date", project.name()));
            return Ok(());
        }
        self.start(project, &environments[index], install(name)).await
    }

    async fn add(&self, project: &Project, environments: &[Environment]) -> Result<(), String> {
        let find = async |text: String| self.find(project, text.trim()).await;
        let Some(chosen) = self.questions.search("Add package: ".into(), find).await else {
            return Ok(());
        };
        let (package, source) = match chosen.strip_suffix(FROM_PYPI) {
            Some(package) => (package, Source::PyPi),
            None => (&*chosen, Source::Conda),
        };
        let mut change = Change::new(package, source);
        let mut features: Vec<&String> =
            environments.iter().flat_map(|own| &own.features).collect();
        features.sort_by_key(|name| (*name != DEFAULT, *name));
        features.dedup();
        if features.iter().any(|name| *name != DEFAULT) {
            let rows = features.iter().map(|feature| {
                let own = environments.iter().filter(|own| own.features.contains(feature));
                let names: Vec<_> = own.map(|own| own.name.as_str()).collect();
                Row { name: feature, detail: names.join(", "), ..Row::default() }
            });
            let label = format!("Add {package} to feature: ");
            let Some(index) = self.choose_row(&label, rows).await else { return Ok(()) };
            if features[index] != DEFAULT {
                change.group = Group::Feature(features[index].clone());
            }
        }
        self.start(project, &environments[0], change.add()).await
    }

    /// Returns the rows for the input of `pixi-add`. Pixi cannot search for the packages of Python,
    /// so the last row offers the input itself for them.
    async fn find(&self, project: &Project, text: &str) -> Result<Vec<Choice>, String> {
        let is_name = |letter: char| letter.is_ascii_alphanumeric() || "-_.".contains(letter);
        let name = text.split(|letter| !is_name(letter)).next().unwrap_or_default();
        if !name.starts_with(|letter: char| letter.is_ascii_alphanumeric()) {
            return Ok(Vec::new());
        }
        sleep(PAUSE).await;
        let mut found = project.search(name, self).await?;
        found.sort_by_key(|one| one.name != name);
        let mut rows = Vec::new();
        if name == text {
            rows.extend(
                found.into_iter().map(|one| Choice { detail: one.version, ..choice(&one.name) }),
            );
        } else if let Some(one) = found.first().filter(|one| one.name == name) {
            // The text has a version after the name.
            let help = format!("The newest version is {}", one.version);
            rows.push(Choice { help, ..choice(text) });
        }
        rows.push(choice(&format!("{text}{FROM_PYPI}")));
        Ok(rows)
    }

    async fn remove(&self, project: &Project, environment: &Environment) -> Result<(), String> {
        let mut dependencies = self.dependencies(project).await?;
        let rows = dependencies.iter().map(|one| Row {
            name: &one.name,
            place: format!("in {}", one.place()),
            detail: one.requirement.clone().unwrap_or_default(),
            help: one.place(),
        });
        let Some(index) = self.choose_row("Remove package: ", rows).await else { return Ok(()) };
        let change = Change::from(dependencies.swap_remove(index));
        self.start(project, environment, change.remove()).await
    }

    /// Removes a package of the list from its place in the manifest, after a question.
    async fn remove_package(
        &self,
        project: &Project,
        environment: &Environment,
        package: &Package,
    ) -> Result<(), String> {
        let mut places = self.dependencies(project).await?;
        places.retain(|one| package.is_from(one) && environment.has(&one.group));
        let Package { name, .. } = package;
        let index = if let [place] = &*places {
            let question = format!("Remove {name} from {} ({})?", project.name(), place.place());
            let answer = self.questions.ask(question, Form::Confirmation).await;
            (answer == Some(Answer::Confirmed(true))).then_some(0)
        } else if places.is_empty() {
            let file = path::name(project.manifest());
            return Err(format!("{file} does not name {name}"));
        } else {
            let names: Vec<_> = places.iter().map(Dependency::place).collect();
            let rows = places.iter().zip(&names).map(|(one, name)| Row {
                name,
                detail: one.requirement.clone().unwrap_or_default(),
                ..Row::default()
            });
            self.choose_row(&format!("Remove {name} from: "), rows).await
        };
        let Some(index) = index else { return Ok(()) };
        let change = Change::from(places.swap_remove(index));
        self.start(project, environment, change.remove()).await
    }

    async fn update(&self, project: &Project, environment: &Environment) -> Result<(), String> {
        let mut dependencies = self.dependencies(project).await?;
        dependencies.sort_by(|one, other| one.name.cmp(&other.name));
        dependencies.dedup_by(|one, other| one.name == other.name);
        let rows = dependencies.iter().map(|one| Choice {
            detail: one.requirement.clone().unwrap_or_default(),
            ..choice(&one.name)
        });
        let choices = [choice(ALL_PACKAGES)].into_iter().chain(rows).collect();
        let form = Form::Choice { choices };
        match self.questions.ask("Update package: ".into(), form).await {
            Some(Answer::Text(name)) if name == ALL_PACKAGES => {
                self.start(project, environment, update(&[])).await
            }
            Some(Answer::Text(name)) => self.start(project, environment, update(&[name])).await,
            _ => Ok(()),
        }
    }

    async fn dependencies(&self, project: &Project) -> Result<Vec<Dependency>, String> {
        let file = project.manifest();
        let text = self.read(file).await.ok_or_else(|| format!("{file} cannot be read"))?;
        let dependencies = Manifest::read(file, &text).dependencies();
        if dependencies.is_empty() {
            return Err(format!("{} does not name a package", project.name()));
        }
        Ok(dependencies)
    }

    async fn list_packages(
        &self,
        project: &Project,
        at: At,
        environments: &[Environment],
    ) -> Result<(), String> {
        let rows = environments.iter().map(|own| Row {
            name: &own.name,
            detail: own.features.join(", "),
            ..Row::default()
        });
        let index = match environments {
            [_] => Some(0),
            _ => self.choose_row("List packages of environment: ", rows).await,
        };
        let Some(index) = index else { return Ok(()) };
        let environment = &environments[index];
        let contents = project.contents(environment, self).await?;
        let mut packages = self.packages.borrow_mut();
        let packages = packages.get_or_insert_with(|| Packages::new(at.clone()));
        packages.at = at;
        self.tell(packages.show(project, environment, &contents, self.width.get()));
        self.tell(vec![FromPlugin::Show { view: packages::VIEW }]);
        Ok(())
    }

    /// Returns the environment of the list of packages.
    fn listed<'a>(&self, environments: &'a [Environment]) -> Result<&'a Environment, String> {
        let packages = self.packages.borrow();
        let name = packages.as_ref().map(|packages| &packages.environment);
        let mut environments = environments.iter();
        let environment = environments.find(|own| Some(&own.name) == name);
        environment.ok_or_else(|| "The environment does not exist any more".into())
    }

    async fn refresh(&self, project: &Project, environment: &Environment) -> Result<(), String> {
        let contents = project.contents(environment, self).await?;
        if let Some(packages) = self.packages.borrow_mut().as_mut() {
            self.tell(packages.show(project, environment, &contents, self.width.get()));
        }
        Ok(())
    }

    /// Whether Pixi can install the environments of a project. The user agrees to this once for each
    /// project, and a file of the plugin keeps the folders of these projects.
    async fn can_install(&self, project: &Project, question: String) -> Result<bool, String> {
        let mut folders = self.agreed().await?;
        if folders.contains(project.folder()) {
            return Ok(true);
        }
        let answer = self.questions.ask(question, Form::Confirmation).await;
        if answer != Some(Answer::Confirmed(true)) {
            return Ok(false);
        }
        folders.insert(project.folder().to_owned());
        let content = serde_json::to_vec(&folders).map_err(|error| error.to_string())?;
        self.calls.call(EditorCall::Save { name: AGREED.into(), content }).await?;
        Ok(true)
    }

    /// Returns the folders of the projects whose environments Pixi can install. The question comes
    /// again if the file is damaged.
    async fn agreed(&self) -> Result<BTreeSet<String>, String> {
        match self.calls.call(EditorCall::Load { name: AGREED.into() }).await? {
            Outcome::Loaded(Some(content)) => {
                Ok(serde_json::from_slice(&content).unwrap_or_default())
            }
            _ => Ok(BTreeSet::new()),
        }
    }

    /// Runs a command in the terminal. If Pixi would install the environment for it, the user must
    /// agree to that first.
    async fn start(
        &self,
        project: &Project,
        environment: &Environment,
        command: Vec<String>,
    ) -> Result<(), String> {
        let state = project.contents(environment, self).await?.state;
        if let Plan::Ask(question) = project.before(command.clone(), state, None)
            && !self.can_install(project, question).await?
        {
            return Ok(());
        }
        let arguments = command.into_iter().skip(1).collect();
        let program = Program { name: PIXI.into(), arguments, folder: project.folder().to_owned() };
        self.calls.call(EditorCall::RunInTerminal(program)).await.map(drop)
    }

    /// Lets the user choose a row, and returns its index.
    async fn choose_row<'a>(
        &self,
        label: &str,
        rows: impl Iterator<Item = Row<'a>>,
    ) -> Option<usize> {
        let mut choices: Vec<Choice> = Vec::new();
        for Row { name, place, detail, help } in rows {
            let is_taken = choices.iter().any(|other| other.name == name);
            let name = if is_taken { format!("{name} {place}") } else { name.to_owned() };
            choices.push(Choice { name, detail, help });
        }
        let form = Form::Choice { choices: choices.clone() };
        match self.questions.ask(label.to_owned(), form).await {
            Some(Answer::Text(name)) => choices.iter().position(|choice| choice.name == name),
            _ => None,
        }
    }
}

/// A row of a list for the user.
#[derive(Default)]
struct Row<'a> {
    name: &'a str,
    /// The words that follow the name if an earlier row has the same one.
    place: String,
    detail: String,
    help: String,
}

fn choice(name: &str) -> Choice {
    Choice { name: name.to_owned(), detail: String::new(), help: String::new() }
}

const fn describe(state: State) -> &'static str {
    match state {
        State::Installed => "installed",
        State::Missing => "not installed",
        State::Different => "not as in the lock file",
    }
}
