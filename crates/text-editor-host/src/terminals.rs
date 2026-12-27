use std::collections::BTreeMap;
use std::env;
use std::path::Path;
use std::sync::Arc;

use text_editor_protocol::{Answer, Event, Problem, TerminalId};

use crate::environment::Environment;
use crate::terminal::{Size, Terminal};

/// The terminals of one window.
pub struct Terminals {
    tell: Arc<dyn Fn(Event) + Send + Sync>,
    running: BTreeMap<TerminalId, Terminal>,
    next: u32,
}

impl Terminals {
    pub fn new(tell: impl Fn(Event) + Send + Sync + 'static) -> Self {
        Self { tell: Arc::new(tell), running: BTreeMap::new(), next: 0 }
    }

    pub const fn number_from(&mut self, first: u32) {
        self.next = first;
    }

    /// Starts a shell in a folder. With an environment, the shell finds the programs of the
    /// environment first.
    pub fn start(
        &mut self,
        folder: Option<&Path>,
        environment: Option<&Environment>,
        size: Size,
    ) -> Result<Answer, Problem> {
        let home = env::home_dir().unwrap_or_default();
        let tell = Arc::clone(&self.tell);
        let terminal = TerminalId(self.next);
        let folder = folder.filter(|folder| folder.is_dir()).unwrap_or(&home);
        let started =
            Terminal::start(terminal, folder, environment, size, move |event| tell(event));
        self.running.insert(terminal, started.map_err(|error| Problem::System(error.to_string()))?);
        self.next += 1;
        Ok(Answer::Terminal { terminal })
    }

    /// Kills a shell. The window receives `Event::Ended` when the thread of the terminal exits.
    pub fn end(&mut self, terminal: TerminalId) -> Result<Answer, Problem> {
        self.running.remove(&terminal).map(|_| Answer::Done).ok_or(Problem::UnknownTerminal)
    }

    pub fn get(&self, terminal: TerminalId) -> Result<&Terminal, Problem> {
        self.running.get(&terminal).ok_or(Problem::UnknownTerminal)
    }
}
