use std::sync::mpsc::Sender;
use std::time::Instant;

use text_editor_protocol::{Answer, FromHost, Problem, Reply};

/// A call that gets its answer later, from another thread. When this value goes away without one,
/// the answer is a problem.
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

    /// Changes the problem of a call without an answer. It is a missing language server at first.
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
