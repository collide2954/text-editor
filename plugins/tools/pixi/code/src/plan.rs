use crate::{Environment, Project, State};

/// What to do about an environment that is not as in the lock file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Plan {
    Nothing,
    /// A question with the answers yes and no. The editor stores the answer for the project.
    Ask(String),
    /// A command for a terminal in the folder of the project.
    Run(Vec<String>),
}

impl Project {
    /// Returns what to do after the user opened a file of the project or the lock file changed.
    /// `answer` is the stored answer to the question, which is asked once.
    pub fn after_opening(
        &self,
        environment: &Environment,
        state: State,
        answer: Option<bool>,
    ) -> Plan {
        if state == State::Installed || !environment.is_supported {
            return Plan::Nothing;
        }
        match answer {
            None => Plan::Ask(self.question()),
            Some(true) => Plan::Run(install(&environment.name)),
            Some(false) => Plan::Nothing,
        }
    }

    /// Returns what to do for a command of the user. Pixi installs the environment before it runs a
    /// task or changes packages, so that the question comes first here too. A stored no does not
    /// apply, since the user has asked for the command.
    pub fn before(&self, command: Vec<String>, state: State, answer: Option<bool>) -> Plan {
        if state == State::Installed || answer == Some(true) {
            Plan::Run(command)
        } else {
            Plan::Ask(self.question())
        }
    }

    fn question(&self) -> String {
        format!("Let Pixi install and update the environments of {}?", self.name())
    }
}

/// Returns the command that installs an environment or updates it to the lock file.
pub fn install(environment: &str) -> Vec<String> {
    ["pixi", "install", "--environment", environment].map(str::to_owned).into()
}
