use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Sender, channel};
use std::thread;

use crate::command::Command;

/// Maximum number of commands in the file.
const MOST: usize = 100;

/// The history of `M-x`, which a separate thread writes to a file on this computer.
#[derive(Debug)]
pub struct Recent {
    commands: Sender<Command>,
}

impl Recent {
    /// Starts the thread and returns the names in the history, with the most recent one first. An
    /// unreadable file counts as empty.
    pub fn start(data: &Path) -> (Self, Vec<String>) {
        let folder = data.to_owned();
        let names = read(&folder);
        let (commands, waiting) = channel::<Command>();
        thread::spawn(move || {
            for command in waiting {
                // An error affects only the order of the commands after the next start.
                let _ = add(&folder, command.name());
            }
        });
        (Self { commands }, names)
    }

    pub fn add(&self, command: Command) {
        let _ = self.commands.send(command);
    }
}

fn file(folder: &Path) -> PathBuf {
    folder.join("commands")
}

fn read(folder: &Path) -> Vec<String> {
    let text = fs::read_to_string(file(folder)).unwrap_or_default();
    text.lines().map(str::to_owned).collect()
}

/// Moves a name to the start of the history. It reads the file again, because another window may
/// have changed it.
fn add(folder: &Path, name: &str) -> io::Result<()> {
    fs::create_dir_all(folder)?;
    let lock = File::create(folder.join("commands.lock"))?;
    lock.lock()?;
    let mut names = read(folder);
    names.retain(|other| other != name);
    names.insert(0, name.to_owned());
    names.truncate(MOST);
    let mut new = tempfile::Builder::new().prefix(".new-").tempfile_in(folder)?;
    new.write_all((names.join("\n") + "\n").as_bytes())?;
    new.persist(file(folder)).map_err(|error| error.error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_command_comes_first_after_a_restart() {
        let data = tempfile::tempdir().unwrap();
        let folder = data.path().join("new");
        assert_eq!(read(&folder), Vec::<String>::new());
        for name in ["save", "undo", "a name of another version", "save"] {
            add(&folder, name).unwrap();
        }
        assert_eq!(Recent::start(&folder).1, ["save", "a name of another version", "undo"]);
        for number in 0..MOST {
            add(&folder, &number.to_string()).unwrap();
        }
        assert_eq!(read(&folder).len(), MOST);
    }

    #[test]
    fn a_thread_writes_the_file() {
        let data = tempfile::tempdir().unwrap();
        let (recent, _) = Recent::start(data.path());
        recent.add(Command::Save);
        let start = std::time::Instant::now();
        while read(data.path()) != ["save"] {
            assert!(start.elapsed().as_secs() < 20);
            thread::yield_now();
        }
    }
}
