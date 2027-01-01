//! A process between a host and a program that the host starts, such as one of a plugin. The system
//! closes its standard input when the host ends, also after a crash. It then ends the program with all
//! processes that the program has started, so that none of them stays behind.

use std::ffi::OsString;
use std::io::{self, sink, stdin};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc::channel;
use std::thread;
use std::time::Duration;

use crate::server::quiet;

/// The time between the request to end and the forced end.
const GRACE: Duration = Duration::from_secs(3);

enum Event {
    Closed,
    Ended(io::Result<ExitStatus>),
}

/// The end of the processes that a program leaves when it ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rest {
    Ends,
    /// For example, a program that keeps the passwords of Git for some minutes.
    Stays,
}

/// Runs a program with its arguments until it ends or until the standard input closes. Returns the
/// exit code of the program. After a signal, the code is 128 and the number of the signal, as in a
/// shell.
///
/// The program runs without a terminal, so that it cannot wait for an input that the user does not see.
pub fn run(words: &[OsString], rest: Rest) -> io::Result<i32> {
    // This fails only if the process runs without a terminal already.
    #[cfg(unix)]
    let _ = rustix::process::setsid();
    let (program, arguments) = words.split_first().ok_or(io::ErrorKind::InvalidInput)?;
    let mut command = Command::new(program);
    command.args(arguments).stdin(Stdio::null());
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    #[cfg(windows)]
    let before = std::time::UNIX_EPOCH.elapsed().unwrap_or_default().as_secs();
    let child = quiet(&mut command).spawn()?;
    #[cfg(windows)]
    let group = Group::of(&child, before);
    #[cfg(unix)]
    let group = Group::of(&child);
    let (sender, events) = channel();
    let closed = sender.clone();
    thread::spawn(move || {
        let _ = io::copy(&mut stdin(), &mut sink());
        let _ = closed.send(Event::Closed);
    });
    thread::spawn(move || {
        let _ = sender.send(Event::Ended(wait(child, group, rest)));
    });
    let mut event = events.recv().map_err(io::Error::other)?;
    if matches!(event, Event::Closed) {
        group.end(false);
        event = events
            .recv_timeout(GRACE)
            .or_else(|_| {
                group.end(true);
                events.recv()
            })
            .map_err(io::Error::other)?;
    }
    match event {
        Event::Ended(status) => status.map(code),
        Event::Closed => Err(io::ErrorKind::BrokenPipe.into()),
    }
}

/// Waits for the end of a program, and then ends the processes that it has left, unless they stay.
#[cfg(unix)]
fn wait(mut child: Child, group: Group, rest: Rest) -> io::Result<ExitStatus> {
    use rustix::process::{WaitId, WaitIdOptions, waitid};

    // This leaves the process in the process table, so that no other group can get its ID yet.
    let options = WaitIdOptions::EXITED | WaitIdOptions::NOWAIT;
    while matches!(waitid(WaitId::Pid(group.0), options), Err(rustix::io::Errno::INTR)) {}
    if rest == Rest::Ends {
        group.end(true);
    }
    child.wait()
}

#[cfg(windows)]
fn wait(mut child: Child, group: Group, rest: Rest) -> io::Result<ExitStatus> {
    let status = child.wait();
    if rest == Rest::Ends {
        group.end(true);
    }
    status
}

fn code(status: ExitStatus) -> i32 {
    #[cfg(unix)]
    if let Some(signal) = std::os::unix::process::ExitStatusExt::signal(&status) {
        return 128 + signal;
    }
    status.code().unwrap_or(1)
}

/// A program with the processes that it has started.
#[cfg(unix)]
#[derive(Clone, Copy)]
struct Group(rustix::process::Pid);

#[cfg(unix)]
impl Group {
    fn of(child: &Child) -> Self {
        Self(rustix::process::Pid::from_child(child))
    }

    /// Ends the processes, either at once or so that they can save their state first.
    fn end(self, at_once: bool) {
        use rustix::process::{Signal, kill_process_group};

        let signal = if at_once { Signal::KILL } else { Signal::TERM };
        let _ = kill_process_group(self.0, signal);
    }
}

#[cfg(windows)]
#[derive(Clone, Copy)]
struct Group {
    program: u32,
    /// The start of the program in seconds.
    start: u64,
}

#[cfg(windows)]
impl Group {
    /// `before` is a time before the start of the program, in seconds. It replaces the start of a
    /// program that has already ended, because the processes that it has left are not older.
    fn of(child: &Child, before: u64) -> Self {
        let program = child.id();
        let pid = sysinfo::Pid::from_u32(program);
        let system = processes(sysinfo::ProcessesToUpdate::Some(&[pid]));
        let start = system.process(pid).map_or(before, sysinfo::Process::start_time);
        Self { program, start }
    }

    /// Ends the processes. Windows cannot ask a process without a window to end.
    fn end(self, _: bool) {
        let system = processes(sysinfo::ProcessesToUpdate::All);
        for id in family(self.program, self.start, &list(&system)) {
            if let Some(process) = system.process(sysinfo::Pid::from_u32(id)) {
                process.kill();
            }
        }
    }
}

#[cfg(windows)]
fn processes(which: sysinfo::ProcessesToUpdate<'_>) -> sysinfo::System {
    let mut system = sysinfo::System::new();
    system.refresh_processes_specifics(which, true, sysinfo::ProcessRefreshKind::nothing());
    system
}

#[cfg(windows)]
fn list(system: &sysinfo::System) -> Vec<Listed> {
    let row = |own: &sysinfo::Process| Listed {
        id: own.pid().as_u32(),
        parent: own.parent().map(sysinfo::Pid::as_u32),
        start: own.start_time(),
    };
    system.processes().values().map(row).collect()
}

/// Returns the name of the newest running process that a program has started.
#[cfg(windows)]
pub(crate) fn name_of_child(program: u32) -> Option<String> {
    let system = processes(sysinfo::ProcessesToUpdate::All);
    let child = newest_child(program, &list(&system))?;
    let name = system.process(sysinfo::Pid::from_u32(child))?.name();
    Some(std::path::Path::new(name).file_stem()?.to_string_lossy().into_owned())
}

/// Returns the ID of the newest process that a running program has started. An older process with this
/// parent belongs to an earlier program with the same ID.
#[cfg(any(windows, test))]
fn newest_child(program: u32, all: &[Listed]) -> Option<u32> {
    let start = all.iter().find(|one| one.id == program)?.start;
    let children = all.iter().filter(|one| one.parent == Some(program) && one.start >= start);
    children.max_by_key(|child| child.start).map(|child| child.id)
}

/// A process in the list of the system.
#[cfg(any(windows, test))]
struct Listed {
    id: u32,
    parent: Option<u32>,
    start: u64,
}

/// Returns the IDs of a program and of the processes that it has started, as far as they run. Windows
/// keeps the ID of a parent that has ended, and a new process can get the same ID. The start of a child is
/// between those of its parent and of the next process with this ID.
#[cfg(any(windows, test))]
fn family(program: u32, start: u64, all: &[Listed]) -> Vec<u32> {
    let mut own = vec![(program, start)];
    let mut next = 0;
    while let Some(&(parent, start)) = own.get(next) {
        let next_start = all.iter().find(|one| one.id == parent && one.start != start);
        let end = next_start.map_or(u64::MAX, |one| one.start);
        for one in all.iter().filter(|one| one.parent == Some(parent)) {
            if (start..end).contains(&one.start) && own.iter().all(|(id, _)| *id != one.id) {
                own.push((one.id, one.start));
            }
        }
        next += 1;
    }
    // Another process can have the ID of the program after its end.
    own.retain(|(id, start)| all.iter().any(|one| one.id == *id && one.start == *start));
    own.into_iter().map(|(id, _)| id).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(rows: &[(u32, u32, u64)]) -> Vec<Listed> {
        let row = |&(id, parent, start)| Listed { id, parent: Some(parent), start };
        rows.iter().map(row).collect()
    }

    #[test]
    fn a_program_ends_with_its_processes_and_no_others() {
        let all = list(&[(1, 0, 5), (7, 1, 10), (8, 7, 10), (9, 8, 12), (20, 1, 11), (21, 20, 12)]);
        assert_eq!(family(7, 10, &all), [7, 8, 9]);
        assert_eq!(family(9, 12, &all), [9]);
    }

    #[test]
    fn a_shell_runs_only_the_processes_that_are_not_older() {
        // The shell has the ID of the program that started the process 50 with the system.
        let mut all = list(&[(7, 1, 100), (50, 7, 20)]);
        assert_eq!(newest_child(7, &all), None);
        all.extend(list(&[(8, 7, 100), (9, 7, 120), (10, 9, 130)]));
        assert_eq!(newest_child(7, &all), Some(9));
        assert_eq!(newest_child(6, &all), None);
    }

    #[test]
    fn a_process_that_is_older_than_the_program_is_not_its_child() {
        // The parent of the process 50 has ended, and the program has its ID now.
        let all = list(&[(7, 1, 100), (50, 7, 20), (51, 50, 30), (52, 50, 200), (8, 7, 100)]);
        assert_eq!(family(7, 100, &all), [7, 8]);
        // The same holds for a process of the program.
        let all = list(&[(7, 1, 100), (8, 7, 120), (50, 8, 110), (9, 8, 120)]);
        assert_eq!(family(7, 100, &all), [7, 8, 9]);
    }

    #[test]
    fn the_processes_of_a_program_that_has_ended_are_found() {
        let left = [(8, 7, 101), (9, 8, 102)];
        assert_eq!(family(7, 100, &list(&left)), [8, 9]);
        // A new process has the ID of the program and its own child.
        let all = list(&[&left[..], &[(7, 1, 300), (30, 7, 301)]].concat());
        assert_eq!(family(7, 100, &all), [8, 9]);
        assert_eq!(family(7, 100, &[]), Vec::<u32>::new());
    }

    #[test]
    fn a_circle_of_parents_has_an_end() {
        let all = list(&[(7, 9, 100), (8, 7, 100), (9, 8, 100)]);
        assert_eq!(family(7, 100, &all), [7, 8, 9]);
    }
}
