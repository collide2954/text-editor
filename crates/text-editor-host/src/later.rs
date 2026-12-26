use std::sync::mpsc::Sender;
use std::time::Instant;

use text_editor_protocol::{Answer, FromHost, Problem, Reply};

/// The pending reply to a call, which another thread can send. Dropping this value without an
/// answer sends a problem instead.
#[derive(Debug)]
pub struct Later {
    id: u64,
    pub asked: Instant,
    sender: Option<Sender<FromHost>>,
    otherwise: Problem,
}

impl Later {
    pub fn new(id: u64, sender: Sender<FromHost>) -> Self {
        let (asked, sender) = (Instant::now(), Some(sender));
        Self { id, asked, sender, otherwise: Problem::NoServer }
    }

    /// Returns the ID of the call.
    pub const fn id(&self) -> u64 {
        self.id
    }

    /// Sets the problem to send if this value is dropped without an answer. The default is
    /// `Problem::NoServer`.
    pub fn or(self, otherwise: Problem) -> Self {
        let mut later = self;
        later.otherwise = otherwise;
        later
    }

    pub fn answer(mut self, result: Result<Answer, Problem>) {
        self.send(result);
    }

    fn send(&mut self, result: Result<Answer, Problem>) {
        if let Some(sender) = self.sender.take() {
            let _ = sender.send(FromHost::Reply(Reply { id: self.id, result }));
        }
    }
}

impl Drop for Later {
    fn drop(&mut self) {
        self.send(Err(self.otherwise.clone()));
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::channel;

    use super::*;

    #[test]
    fn each_call_gets_one_answer() {
        let (sender, replies) = channel();
        Later::new(1, sender.clone()).answer(Ok(Answer::Done));
        drop(Later::new(2, sender.clone()));
        drop(Later::new(3, sender).or(Problem::NotText));
        let reply = |id, result| FromHost::Reply(Reply { id, result });
        let missing = [reply(2, Err(Problem::NoServer)), reply(3, Err(Problem::NotText))];
        let expected = [vec![reply(1, Ok(Answer::Done))], missing.to_vec()].concat();
        assert_eq!(replies.iter().collect::<Vec<_>>(), expected);
    }
}
