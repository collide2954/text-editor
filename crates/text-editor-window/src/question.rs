/// A question that comes by itself. It waits in the line at the bottom without the keyboard, so
/// that no typed letter is an answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Question {
    /// A plugin wants to run a program.
    Run { plugin: String, name: String, program: String },
}

impl Question {
    pub fn text(&self) -> String {
        match self {
            Self::Run { name, program, .. } => format!(
                "The {name} plugin wants to run {program}. C-c y allows it, C-c n does not."
            ),
        }
    }

    /// What the user reads after a no.
    pub fn refusal(&self) -> String {
        match self {
            Self::Run { name, program, .. } => format!("The {name} plugin does not run {program}"),
        }
    }
}
