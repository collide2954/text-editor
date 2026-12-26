use std::collections::HashMap;
use std::sync::Arc;

use text_editor_plugin::keys::{Binding, Mode, Moves, Name, Start, Step};
use text_editor_plugin::{KeysFile, Manifest, Package};

use crate::command::Command;
use crate::editor::CANCEL;
use crate::key::Key;
use crate::plugins::PluginFile;

pub type KeyTable = PluginFile<Arc<Table>>;

/// The keys that a table cannot change, beside `C-g`. The user can always answer a question, and
/// select other keys.
const KEPT: [&str; 3] = ["C-c y", "C-c n", "M-x"];

/// The modes of a key table, with the names of the keys and the commands checked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Table {
    pub start: Start,
    modes: Vec<ModeKeys>,
    /// The short names of commands in `M-x`.
    pub names: HashMap<String, Command>,
}

/// A mode with its keys.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModeKeys {
    pub mode: Mode,
    keys: Bindings,
    after: Bindings,
}

type Bindings = HashMap<Vec<Key>, Entry>;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Entry {
    steps: Arc<[Step]>,
    words: String,
}

/// The result of a search for a key sequence.
pub enum Match {
    /// The steps, and the typed character if the sequence takes one.
    Steps(Arc<[Step]>, Option<char>),
    /// The start of a longer sequence.
    Start,
    Nothing,
}

impl KeyTable {
    /// Reads the key table of a package, if it has one.
    pub fn read(package: &Package) -> Result<Vec<Self>, String> {
        let Manifest { id, name, commands, .. } = &package.manifest;
        let is_own = |name: &str| commands.iter().any(|command| command.name == name);
        let Some(file) = package.keys()? else { return Ok(Vec::new()) };
        let file = Arc::new(Table::new(&file, is_own)?);
        Ok(vec![Self { id: id.clone(), name: name.clone(), file }])
    }
}

impl Table {
    /// Checks the names of the keys and the commands, which belong to the window.
    fn new(file: &KeysFile, is_own: impl Fn(&str) -> bool) -> Result<Self, String> {
        let wrong = |line: usize, reason: &str| format!("line {line} of its keys: {reason}");
        let command = |name: &str| match Command::find(name) {
            Some(own) if own.needs_user() => Err(format!("only the user can run {name:?}")),
            Some(own) => Ok(own),
            None => Err(format!("{name:?} is not a step or a command")),
        };
        let read = |bindings: &[Binding]| {
            let mut read = Bindings::new();
            for Binding { keys, steps, words, line } in bindings {
                let wrong = |reason: String| wrong(*line, &reason);
                let keys: Vec<Key> = keys
                    .split(' ')
                    .map(str::parse)
                    .collect::<Result<_, _>>()
                    .map_err(|error: crate::key::UnknownKey| wrong(error.to_string()))?;
                let is_hidden = |kept: &&str| {
                    let mut pairs = keys.iter().zip(kept.split(' ').map(str::parse::<Key>));
                    pairs.all(|(own, kept)| kept.is_ok_and(|kept| own.stands_for(kept)))
                };
                let hidden = KEPT.into_iter().find(is_hidden);
                if let Some(kept) = hidden.or(keys.contains(&CANCEL).then_some("C-g")) {
                    return Err(wrong(format!("{kept} has the same meaning with any table")));
                }
                let reason = steps.iter().find_map(|step| match step {
                    Step::Command(name) if is_own(name) => None,
                    Step::Command(name) => command(name).err(),
                    Step::Press(_) if steps.len() > 1 => {
                        Some("press has to be the only step of a key".into())
                    }
                    Step::Press(name) if name.parse::<Key>().is_err() => {
                        Some(format!("{name:?} is not a key"))
                    }
                    _ => None,
                });
                if let Some(reason) = reason {
                    return Err(wrong(reason));
                }
                // The first set of a mode takes precedence.
                let entry = || Entry { steps: steps.as_slice().into(), words: words.clone() };
                read.entry(keys).or_insert_with(entry);
            }
            Ok(read)
        };
        let modes = file.modes.iter().map(|mode| {
            Ok(ModeKeys { keys: read(&mode.keys)?, after: read(&mode.after)?, mode: mode.clone() })
        });
        let modes = modes.collect::<Result<_, String>>()?;
        let name = |Name { name, command: own, line }: &Name| {
            if Command::find(name).is_some() || is_own(name) {
                return Err(wrong(*line, &format!("{name:?} is already the name of a command")));
            }
            let own = command(own).map_err(|reason| wrong(*line, &reason))?;
            Ok((name.clone(), own))
        };
        let names = file.names.iter().map(name).collect::<Result<_, String>>()?;
        Ok(Self { start: file.start, modes, names })
    }

    pub(crate) fn with_moves(&self, moves: Moves) -> Option<usize> {
        self.modes.iter().position(|mode| mode.mode.moves == moves)
    }

    pub(crate) fn mode(&self, mode: usize) -> &ModeKeys {
        &self.modes[mode]
    }
}

impl ModeKeys {
    /// Returns the key sequences before the keys of a listing or a view, or after them, with their
    /// names and descriptions. The name of a command is its own, and other steps have the words of
    /// the table.
    pub fn bindings(&self, is_first: bool) -> Vec<(&[Key], &str, &str)> {
        let own = if is_first { &self.keys } else { &self.after };
        let binding = |(keys, entry)| {
            let (keys, Entry { words, .. }): (&Vec<Key>, &Entry) = (keys, entry);
            let help = Command::find(words).map_or("", Command::help);
            (keys.as_slice(), words.as_str(), help)
        };
        own.iter().map(binding).collect()
    }

    /// Returns the keys with the usual meaning of a key that this mode uses itself, or `None` for
    /// another key.
    pub fn instead_of(&self, key: Key) -> Option<Vec<Key>> {
        if matches!(self.find(&[key], true), Match::Nothing) {
            return None;
        }
        let find = |step: &Step| {
            let mut own = self.keys.iter().filter(|(_, entry)| *entry.steps == [step.clone()]);
            own.next().map(|(keys, _)| keys.clone())
        };
        let literal = || find(&Step::Literal).map(|keys| [keys, vec![key]].concat());
        find(&Step::Press(key.to_string())).or_else(literal)
    }

    /// Whether these keys and a typed character run only this step.
    pub fn leads_to(&self, keys: &[Key], step: &Step) -> bool {
        let entry = self.keys.get(&[keys, &[Key::ANY]].concat());
        entry.is_some_and(|entry| *entry.steps == [step.clone()])
    }

    /// Finds a key sequence before the keys of a listing or a view, or after them.
    pub fn find(&self, keys: &[Key], is_first: bool) -> Match {
        let own = if is_first { &self.keys } else { &self.after };
        if let Some(entry) = own.get(keys) {
            return Match::Steps(Arc::clone(&entry.steps), None);
        }
        let any = keys.split_last().and_then(|(last, before)| Some((last.typed()?, before)));
        if let Some((typed, before)) = any
            && let Some(entry) = own.get(&[before, &[Key::ANY]].concat())
        {
            return Match::Steps(Arc::clone(&entry.steps), Some(typed));
        }
        if own.keys().any(|own| own.starts_with(keys)) { Match::Start } else { Match::Nothing }
    }
}
