use std::sync::mpsc::Sender;
use std::time::Instant;

use text_editor_protocol::{Answer, FromHost, Problem, Reply};

/// A call that gets its answer later, from another thread. When this value goes away without one,
/// the answer is that no language server runs.
#[derive(Debug)]
pub struct Later {
    id: u64,
    pub asked: Instant,
    sender: Option<Sender<FromHost>>,
}

impl Later {
    pub fn new(id: u64, sender: Sender<FromHost>) -> Self {
        Self { id, asked: Instant::now(), sender: Some(sender) }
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
        self.send(Err(Problem::NoServer));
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
        drop(Later::new(2, sender));
        let reply = |id, result| FromHost::Reply(Reply { id, result });
        let expected = [reply(1, Ok(Answer::Done)), reply(2, Err(Problem::NoServer))];
        assert_eq!(replies.iter().collect::<Vec<_>>(), expected);
    }
}
