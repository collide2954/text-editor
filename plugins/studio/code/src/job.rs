//! Programs that run for a file while the user works on it, and that the user can stop.

use text_editor_interface::{Calls, Program, ProgramOutput, Stream};
use tokio::select;
use tokio::sync::oneshot;

use crate::kernel::printed;

/// Maximum number of bytes of the output of a program that are kept.
const LONGEST: usize = 4 * 1024 * 1024;

/// A program that runs. It ends if this is dropped.
#[derive(Debug)]
pub struct Job(Option<oneshot::Sender<()>>);

/// Waits for the end of a [`Job`].
pub type Stopped = oneshot::Receiver<()>;

impl Job {
    pub fn new() -> (Self, Stopped) {
        let (running, stopped) = oneshot::channel();
        (Self(Some(running)), stopped)
    }

    pub fn stop(&mut self) {
        self.0 = None;
    }

    pub const fn is_stopped(&self) -> bool {
        self.0.is_none()
    }
}

/// The end of a program.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Ended {
    /// Whether it did its work.
    pub is_done: bool,
    /// Its output, or the reason why it did not start.
    pub log: String,
}

/// Runs a program until its end or until the user stops it.
pub async fn run(
    calls: &Calls,
    program: Program,
    variables: Vec<(String, String)>,
    mut stopped: Stopped,
) -> Ended {
    let mut running = calls.start(program, variables);
    let (mut output, mut is_stopped) = (Lines::default(), false);
    loop {
        select! {
            part = running.next() => {
                let Some((stream, part)) = part else { break };
                output.add(stream, &part);
            }
            _ = &mut stopped, if !is_stopped => {
                running.stop();
                is_stopped = true;
            }
        }
    }
    let end = running.end().await;
    let is_done = end == Ok(Some(0));
    let mut log = printed(&String::from_utf8_lossy(&output.finish()));
    if let Err(reason) = end {
        log.push_str(&reason);
    }
    let log = log.lines().map(str::trim_end).collect::<Vec<_>>().join("\n").trim().to_owned();
    Ended { is_done, log }
}

/// Runs a script with the Python of the project, without the modules in its folder.
pub async fn python(
    calls: &Calls,
    folder: &str,
    script: &str,
    words: &[&str],
) -> Result<ProgramOutput, String> {
    let words = [&["-I", "-X", "utf8", "-c", script], words].concat();
    calls.run(program("python", &words, folder), Vec::new()).await
}

pub fn program(name: &str, words: &[&str], folder: &str) -> Program {
    let arguments = words.iter().map(|&word| word.to_owned()).collect();
    Program { name: name.into(), arguments, folder: folder.into() }
}

/// The output of a program. The parts of its two streams arrive in any order, so a line of one stream
/// is only added once it is complete.
#[derive(Default)]
struct Lines {
    whole: Vec<u8>,
    /// The start of the next line of the output and of the errors.
    rest: [Vec<u8>; 2],
}

impl Lines {
    fn add(&mut self, stream: Stream, part: &[u8]) {
        let rest = &mut self.rest[usize::from(stream == Stream::Errors)];
        rest.extend(part);
        let end = rest.iter().rposition(|&byte| byte == b'\n').map_or(0, |end| end + 1);
        self.whole.extend(rest.drain(..end));
        for own in [&mut self.whole, rest] {
            own.drain(..own.len().saturating_sub(LONGEST));
        }
    }

    fn finish(self) -> Vec<u8> {
        let [output, errors] = self.rest;
        let end: &[u8] = if output.is_empty() { b"" } else { b"\n" };
        [&*self.whole, &*output, end, &*errors].concat()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lines_of_the_two_streams_stay_whole() {
        let mut lines = Lines::default();
        for (stream, part) in [
            (Stream::Output, "Render"),
            (Stream::Errors, "Output created: a.html\nW"),
            (Stream::Output, "ing\nDo"),
            (Stream::Errors, "arning"),
            (Stream::Output, "ne"),
        ] {
            lines.add(stream, part.as_bytes());
        }
        let text = String::from_utf8(lines.finish()).unwrap();
        assert_eq!(text, "Output created: a.html\nRendering\nDone\nWarning");

        let mut lines = Lines::default();
        for _ in 0..3 {
            lines.add(Stream::Output, &vec![b'a'; LONGEST]);
        }
        assert_eq!(lines.finish().len(), LONGEST + 1);
    }
}
