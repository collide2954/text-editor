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

    /// Starts a shell in a folder, with the programs of an environment before all others.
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

    /// Ends a shell. The window hears of it when its thread has ended.
    pub fn end(&mut self, terminal: TerminalId) -> Result<Answer, Problem> {
        self.running.remove(&terminal).map(|_| Answer::Done).ok_or(Problem::UnknownTerminal)
    }

    /// A terminal, or else the one that started last.
    pub fn get_or_last(&self, terminal: Option<TerminalId>) -> Result<&Terminal, Problem> {
        let last = || self.running.values().next_back().ok_or(Problem::UnknownTerminal);
        terminal.map_or_else(last, |terminal| self.get(terminal))
    }

    pub fn get(&self, terminal: TerminalId) -> Result<&Terminal, Problem> {
        self.running.get(&terminal).ok_or(Problem::UnknownTerminal)
    }
}
