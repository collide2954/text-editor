use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::thread;
use std::time::{Duration, Instant};

/// Timers that deliver a value after a delay. One thread serves all of them.
pub struct Alarms<T> {
    sender: Sender<(Instant, T)>,
}

impl<T: Send + 'static> Alarms<T> {
    pub fn start(tell: impl Fn(T) + Send + 'static) -> Self {
        let (sender, receiver) = channel();
        thread::spawn(move || {
            let mut waiting: Vec<(Instant, T)> = Vec::new();
            loop {
                let next = waiting.first().map(|(time, _)| *time);
                let new = match next {
                    Some(time) => {
                        receiver.recv_timeout(time.saturating_duration_since(Instant::now()))
                    }
                    None => receiver.recv().map_err(|_| RecvTimeoutError::Disconnected),
                };
                match new {
                    Ok(alarm) => waiting.push(alarm),
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => return,
                }
                // If `tell` blocks for a while, several timers can be due, and some of them can
                // still be in the channel.
                waiting.extend(receiver.try_iter());
                waiting.sort_by_key(|(time, _)| *time);
                let now = Instant::now();
                for (_, value) in waiting.extract_if(.., |(time, _)| *time <= now) {
                    tell(value);
                }
            }
        });
        Self { sender }
    }

    pub fn set(&self, after: Duration, value: T) {
        let _ = self.sender.send((Instant::now() + after, value));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_nearest_alarm_comes_first() {
        let (sender, told) = channel();
        let alarms = Alarms::start(move |value| sender.send(value).unwrap());
        alarms.set(Duration::from_millis(200), "late");
        alarms.set(Duration::from_millis(1), "early");
        let long = Duration::from_secs(20);
        assert_eq!([told.recv_timeout(long), told.recv_timeout(long)], [Ok("early"), Ok("late")]);
    }

    #[test]
    fn alarms_keep_their_order_after_a_delay() {
        let ((sender, told), (go_on, wait)) = (channel(), channel());
        let alarms = Alarms::start(move |value| {
            sender.send(value).unwrap();
            if value == "delay" {
                wait.recv().unwrap();
            }
        });
        let long = Duration::from_secs(20);
        alarms.set(Duration::ZERO, "delay");
        assert_eq!(told.recv_timeout(long), Ok("delay"));
        alarms.set(Duration::from_millis(20), "late");
        alarms.set(Duration::from_millis(1), "early");
        thread::sleep(Duration::from_millis(40));
        go_on.send(()).unwrap();
        assert_eq!([told.recv_timeout(long), told.recv_timeout(long)], [Ok("early"), Ok("late")]);
    }
}
