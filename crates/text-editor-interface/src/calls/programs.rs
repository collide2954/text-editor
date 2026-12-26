//! The programs that a plugin runs through the editor.

use std::fmt;
use std::pin::Pin;

use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

use super::{Calls, WRONG};
use crate::{Call, Outcome, Program, RequestId, Stream};

/// The maximum size in bytes of an output that [`Calls::run`] collects.
pub const LARGEST_OUTPUT: usize = 16 * 1024 * 1024;

/// A part of the output of a program.
pub type Part = (Stream, Vec<u8>);

/// The whole output of a program that has ended.
#[derive(Clone, PartialEq, Eq)]
pub struct ProgramOutput {
    /// The exit code, or `None` if it is not known.
    pub code: Option<i32>,
    pub output: Vec<u8>,
    pub errors: Vec<u8>,
}

impl fmt::Debug for ProgramOutput {
    /// Leaves out the data, which can contain a secret.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self { code, output, errors } = self;
        write!(f, "ProgramOutput({code:?}, {}, {})", output.len(), errors.len())
    }
}

/// A program that runs. It ends if this is dropped.
pub struct RunningProgram<'a> {
    calls: &'a Calls,
    request: RequestId,
    printed: UnboundedReceiver<Part>,
    outcome: Pin<Box<dyn Future<Output = Result<Outcome, String>>>>,
}

impl RunningProgram<'_> {
    /// Returns the next part of the output, or `None` after the last one. If the caller drops the
    /// future, nothing is lost.
    pub async fn next(&mut self) -> Option<Part> {
        self.printed.recv().await
    }

    /// Ends the program. The rest of its output and its exit code follow as usual.
    pub fn stop(&self) {
        self.calls.send(Call::Stop { request: self.request });
    }

    /// Waits for the end of the program, and returns its exit code.
    pub async fn end(mut self) -> Result<Option<i32>, String> {
        match (&mut self.outcome).await? {
            Outcome::Exited { code } => Ok(code),
            _ => Err(WRONG.into()),
        }
    }
}

impl fmt::Debug for RunningProgram<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "RunningProgram({})", self.request.0)
    }
}

impl Drop for RunningProgram<'_> {
    fn drop(&mut self) {
        if self.calls.waiting.borrow_mut().remove(&self.request).is_some() {
            self.calls.programs.borrow_mut().remove(&self.request);
            self.calls.send(Call::Stop { request: self.request });
        }
    }
}

impl Calls {
    /// Starts a program with additional environment variables.
    pub fn start(&self, program: Program, variables: Vec<(String, String)>) -> RunningProgram<'_> {
        let (sender, printed) = unbounded_channel();
        let request = RequestId(self.next.get());
        let outcome = Box::pin(self.call(Call::Start { program, variables }));
        self.programs.borrow_mut().insert(request, sender);
        RunningProgram { calls: self, request, printed, outcome }
    }

    /// Runs a program until its end, and returns its output. If the caller drops the future, the
    /// program ends.
    pub async fn run(
        &self,
        program: Program,
        variables: Vec<(String, String)>,
    ) -> Result<ProgramOutput, String> {
        let name = program.name.clone();
        let mut running = self.start(program, variables);
        let (mut output, mut errors) = (Vec::new(), Vec::new());
        while let Some((stream, part)) = running.next().await {
            let own = match stream {
                Stream::Output => &mut output,
                Stream::Errors => &mut errors,
            };
            own.extend(part);
            if own.len() > LARGEST_OUTPUT {
                return Err(format!("The output of {name} is too large"));
            }
        }
        Ok(ProgramOutput { code: running.end().await?, output, errors })
    }
}
