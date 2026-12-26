//! Git commands that talk to a server. Each one runs beside the other jobs, and the user can stop it.
//!
//! None of them waits for an input. Another process runs Git without a terminal, so that neither Git nor
//! SSH can ask there. A program for passwords with a window of its own still works.

use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{ChildStdin, Command, ExitStatus, Output, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Duration;

use text_editor_protocol::{Answer, Problem, Push, RemoteBranch, can_force};

use super::look::Look;
use super::prepared;
use crate::later::Later;

/// The time for the rest of the output after the end of Git. A program that a hook has left behind can
/// keep the output open for a long time.
const REST: Duration = Duration::from_secs(1);

/// The maximum number of bytes that are kept of each output.
const LONGEST: usize = 256 * 1024;

#[derive(Debug)]
enum Run {
    Starting,
    /// Git ends as soon as this input closes.
    Running(#[expect(dead_code, reason = "only its end matters")] ChildStdin),
    Stopped,
}

/// The steps that are running, by the ID of their call.
type Runs = Arc<Mutex<BTreeMap<u64, Run>>>;

fn locked(runs: &Runs) -> MutexGuard<'_, BTreeMap<u64, Run>> {
    runs.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Debug)]
pub struct Network {
    /// The path of this program, which also runs Git.
    host: PathBuf,
    runs: Runs,
}

impl Network {
    pub fn new(host: &Path) -> Self {
        Self { host: host.to_owned(), runs: Runs::default() }
    }

    /// Runs a step on a thread of its own.
    pub fn start(
        &self,
        later: Later,
        step: impl FnOnce(&Line) -> Result<Answer, Problem> + Send + 'static,
    ) {
        let line = Line { host: self.host.clone(), runs: self.runs.clone(), id: later.id() };
        locked(&self.runs).insert(line.id, Run::Starting);
        thread::spawn(move || {
            let result = step(&line);
            let run = locked(&line.runs).remove(&line.id);
            // A step that ended before the stop has its own answer.
            let is_stopped = result.is_err() && matches!(run, Some(Run::Stopped));
            later.answer(if is_stopped { Err(Problem::Stopped) } else { result });
        });
    }

    pub fn stop(&self, call: u64) {
        if let Some(run) = locked(&self.runs).get_mut(&call) {
            *run = Run::Stopped;
        }
    }
}

/// The connection of one step to its Git commands.
#[derive(Debug)]
pub struct Line {
    host: PathBuf,
    runs: Runs,
    id: u64,
}

impl Line {
    /// Runs a Git command until its end or until the user stops it.
    fn run(&self, look: &Look, arguments: &[&str]) -> Result<Output, Problem> {
        let start = |error| Problem::System(format!("Could not start Git: {error}"));
        let mut command = Command::new(&self.host);
        command.args(["session", "git"]);
        let git = prepared(&mut command, &look.top).args(arguments).stdin(Stdio::piped());
        // The causes of a failure are known only in English.
        git.env("LANGUAGE", "en").env("GIT_EDITOR", ":");
        if env::var_os("SSH_ASKPASS_REQUIRE").is_none() {
            // On Windows, SSH would otherwise ask in a console without a window.
            git.env("SSH_ASKPASS_REQUIRE", "force");
        }
        let mut git = git.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(start)?;
        let input = git.stdin.take();
        let outputs = (git.stdout.take().map(read), git.stderr.take().map(read));
        match locked(&self.runs).get_mut(&self.id) {
            Some(run @ Run::Starting) => {
                if let Some(input) = input {
                    *run = Run::Running(input);
                }
            }
            // The input closes here, which stops Git at once.
            _ => drop(input),
        }
        let status = git.wait().map_err(start)?;
        if let Some(run @ Run::Running(_)) = locked(&self.runs).get_mut(&self.id) {
            *run = Run::Starting;
        }
        let [stdout, stderr] =
            [outputs.0, outputs.1].map(|output| output.map_or_default(|parts| rest(&parts)));
        Ok(Output { status, stdout, stderr })
    }
}

/// Reads an output on another thread.
fn read(mut output: impl Read + Send + 'static) -> Receiver<Vec<u8>> {
    let (sender, parts) = channel();
    thread::spawn(move || {
        let mut buffer = [0; 4096];
        while let Ok(count @ 1..) = output.read(&mut buffer) {
            if sender.send(buffer[..count].to_vec()).is_err() {
                return;
            }
        }
    });
    parts
}

/// Returns an output after the end of its program.
fn rest(parts: &Receiver<Vec<u8>>) -> Vec<u8> {
    let mut all = Vec::new();
    while let Ok(part) = parts.recv_timeout(REST) {
        all.extend(part);
        if all.len() > LONGEST {
            all.truncate(LONGEST);
            break;
        }
    }
    all
}

/// Sends the current branch to a server.
pub fn push(line: &Line, look: &Look, own: &Push) -> Result<Answer, Problem> {
    let Push { branch, commit, to, sets_upstream, replaces } = own;
    if replaces.is_some() && !can_force(&to.branch) {
        return Err(Problem::BadChange);
    }
    check(look, to)?;
    if look.current() != (Some(branch.clone()), Some(commit.clone())) {
        return Err(Problem::Outdated);
    }
    let name = format!("refs/heads/{}", to.branch);
    let lease = replaces.as_ref().map(|old| format!("--force-with-lease={name}:{old}"));
    let mut arguments = vec!["push", "--porcelain"];
    arguments.extend(sets_upstream.then_some("--set-upstream"));
    arguments.extend(lease.as_deref());
    let refs = format!("refs/heads/{branch}:{name}");
    arguments.extend(["--", &to.remote, &refs]);
    let output = line.run(look, &arguments)?;
    let list = shown(&output.stdout);
    let (states, mut text) = results(&list, &refs);
    text.push_str(&shown(&output.stderr));
    if output.status.success() {
        let is_same = !states.is_empty() && states.iter().all(|(sign, _)| *sign == "=");
        return Ok(Answer::Pushed { is_same, output: text });
    }
    let refused = states.iter().find(|(sign, _)| *sign == "!").map(|(_, summary)| *summary);
    let reason = refused.map(|summary| {
        let (kind, cause) = summary.split_once("] ").unwrap_or((summary, ""));
        let cause = cause.trim_start_matches('(').trim_end_matches(')');
        match (kind, cause) {
            (_, "fetch first" | "non-fast-forward" | "needs force") => {
                (format!("{to} has commits that are not in {branch}. Pull them first"), true)
            }
            (_, "stale info") => {
                (format!("{to} has changed since the last fetch, so it stays as it is"), true)
            }
            ("[remote rejected", _) => (format!("The server refuses the push: {cause}"), false),
            _ => (format!("Git could not push: {summary}"), false),
        }
    });
    Err(failure(text, output.status, reason))
}

/// Separates the results of a push from the lines that a hook has written before them. The result for a
/// branch has a sign, both names and a summary. The line before it is the address of the server.
fn results<'a>(list: &'a str, refs: &str) -> (Vec<(&'a str, &'a str)>, String) {
    let state = |line: &'a str| {
        let mut parts = line.splitn(3, '\t');
        let (sign, names, summary) = (parts.next()?, parts.next()?, parts.next()?);
        (names == refs).then_some((sign, summary))
    };
    let lines: Vec<_> = list.lines().collect();
    let is_state = |index: Option<usize>| {
        index.and_then(|index| lines.get(index)).is_some_and(|line| state(line).is_some())
    };
    let is_of_hook = |index: usize| match lines[index] {
        "Done" => !is_state(index.checked_sub(1)),
        line if line.starts_with("To ") => !is_state(Some(index + 1)),
        _ => !is_state(Some(index)),
    };
    let of_hook = (0..lines.len()).filter(|&index| is_of_hook(index));
    let of_hook = of_hook.flat_map(|index| [lines[index], "\n"]).collect();
    (lines.iter().filter_map(|line| state(line)).collect(), of_hook)
}

/// Gets the new commits of one remote or of all of them, or of only one branch.
pub fn fetch(
    line: &Line,
    look: &Look,
    remote: Option<&str>,
    branch: Option<&RemoteBranch>,
) -> Result<Answer, Problem> {
    let name = branch.map(|own| format!("refs/heads/{}", own.branch));
    match (remote, branch) {
        (_, Some(branch)) => check(look, branch)?,
        (Some(remote), _) => check_remote(look, remote)?,
        _ => {}
    }
    let mut arguments = vec!["fetch"];
    match branch.map(|own| own.remote.as_str()).or(remote) {
        Some(remote) => arguments.extend(["--", remote]),
        None => arguments.push("--all"),
    }
    arguments.extend(name.as_deref());
    let before: BTreeSet<_> = look.known().map_err(Problem::System)?.into_iter().collect();
    let output = line.run(look, &arguments)?;
    if !output.status.success() {
        let is_gone = shown(&output.stderr).contains("couldn't find remote ref");
        let gone = branch.filter(|_| is_gone);
        let reason = gone.map(|own| (format!("There is no {own}"), true));
        return Err(failure(shown(&output.stderr), output.status, reason));
    }
    let commit = branch.and_then(|_| look.git(&["rev-parse", "--verify", "FETCH_HEAD"]).ok());
    let after = look.known().map_err(Problem::System)?;
    let changed = after.into_iter().filter(|own| !before.contains(own)).map(|(name, _)| name);
    Ok(Answer::Fetched {
        changed: changed.collect(),
        commit: commit.map(|commit| commit.trim_end().to_owned()),
        output: shown(&output.stderr),
    })
}

fn check_remote(look: &Look, remote: &str) -> Result<(), Problem> {
    let remotes = look.remotes(None).map_err(Problem::System)?;
    let is_known = remotes.iter().any(|own| own == remote);
    is_known.then_some(()).ok_or_else(|| Problem::System(format!("There is no remote {remote}")))
}

fn check(look: &Look, branch: &RemoteBranch) -> Result<(), Problem> {
    check_remote(look, &branch.remote)?;
    let name = format!("refs/heads/{}", branch.branch);
    let wrong = |_| Problem::System(format!("{} is not a valid name", branch.branch));
    look.git(&["check-ref-format", &name]).map(drop).map_err(wrong)
}

/// Returns the reason why a command has failed, unless the caller knows it.
fn failure(output: String, status: ExitStatus, reason: Option<(String, bool)>) -> Problem {
    let (reason, is_clear) = reason
        .or_else(|| Some((missing_sign_in(&output)?, true)))
        .unwrap_or_else(|| (first_reason(&output, status), false));
    Problem::GitFailed { reason, output, is_clear }
}

/// Returns the message for a server that wants to know who the user is.
fn missing_sign_in(text: &str) -> Option<String> {
    let after = |start: &str| text.lines().find_map(|line| Some(line.split_once(start)?.1));
    let before = |end: &str| text.lines().find_map(|line| Some(line.split_once(end)?.0));
    let address = |rest: &str| rest.split('\'').next().unwrap_or_default().to_owned();
    if let Some(rest) =
        after("could not read Username for '").or(after("could not read Password for '"))
    {
        return Some(format!(
            "Git is missing the password for {}. Sign in once in a terminal",
            address(rest)
        ));
    }
    if let Some(rest) = after("Authentication failed for '") {
        return Some(format!("{} does not accept the password that Git has", address(rest)));
    }
    if text.contains("Host key verification failed") {
        return Some("SSH does not know the server yet. Connect to it once in a terminal".into());
    }
    let user = before(": Permission denied (")?;
    Some(format!("{user} does not accept your SSH key, or it needs a password"))
}

/// Returns the line that probably says why a command has failed.
fn first_reason(text: &str, status: ExitStatus) -> String {
    let mut lines = text.lines().filter(|line| !line.trim().is_empty());
    let own = lines.clone().find_map(|line| line.strip_prefix("fatal: "));
    let first = own.or_else(|| lines.next());
    first.map_or_else(|| format!("Git failed: {status}"), |line| line.trim().to_owned())
}

/// Returns an output without the parts that only a terminal uses. A server can send any characters.
fn shown(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let line = |line: &str| {
        // A progress writes over its own line.
        let line = line.trim_end().rsplit('\r').next().unwrap_or_default();
        let is_shown = |character: &char| *character == '\t' || !character.is_control();
        line.chars().filter(is_shown).collect::<String>().trim_end().to_owned()
    };
    text.lines().map(line).collect::<Vec<_>>().join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_sign_in_has_a_clear_message() {
        for (text, expected) in [
            (
                "fatal: could not read Username for 'https://example.com': terminal prompts disabled",
                Some(
                    "Git is missing the password for https://example.com. Sign in once in a terminal",
                ),
            ),
            (
                "remote: Wrong\nfatal: Authentication failed for 'https://example.com/a.git/'",
                Some("https://example.com/a.git/ does not accept the password that Git has"),
            ),
            (
                "git@example.com: Permission denied (publickey).\nfatal: Could not read",
                Some("git@example.com does not accept your SSH key, or it needs a password"),
            ),
            (
                "No ED25519 host key is known.\nHost key verification failed.",
                Some("SSH does not know the server yet. Connect to it once in a terminal"),
            ),
            ("fatal: unable to access 'https://example.com/': Timeout", None),
        ] {
            assert_eq!(missing_sign_in(text).as_deref(), expected);
        }
    }

    #[test]
    fn the_lines_of_a_hook_are_not_results() {
        let refs = "refs/heads/a:refs/heads/b";
        let state = format!("=\t{refs}\t[up to date]");
        let other = "!\trefs/heads/x:refs/heads/x\t[rejected]";
        let list =
            format!("To do\n{other}\nDone\nTo /server\n{state}\nDone\nTo two\n{state}\nDone");
        let expected = (vec![("=", "[up to date]"); 2], format!("To do\n{other}\nDone\n"));
        assert_eq!(results(&list, refs), expected);
        assert_eq!(results("", refs), (Vec::new(), String::new()));
    }

    #[test]
    fn the_output_has_no_signs_for_a_terminal() {
        let text = b"remote: 10%\rremote: 100%   \nremote: \x1b[31mred\x07\r\n\tb\xff";
        assert_eq!(shown(text), "remote: 100%\nremote: [31mred\n\tb\u{fffd}");
    }
}
