use std::collections::VecDeque;

use crate::line::Line;

/// The time that one line costs. Most servers close the connection of a client that sends more than
/// this for a longer time.
const COST: i64 = 2_000;
/// The time that can be used at once, for five lines.
const MOST: i64 = 5 * COST;

/// The lines that wait until the server accepts them.
#[derive(Debug)]
pub(crate) struct Outbox {
    /// The lines that a delay would break, such as the answer to a `PING`.
    urgent: VecDeque<Line>,
    /// The lines of the user, with the number of the message.
    own: VecDeque<(Line, Option<u64>)>,
    /// The other requests, such as those for old messages.
    late: VecDeque<Line>,
    credit: i64,
    since: i64,
    pub(crate) is_limited: bool,
}

impl Outbox {
    pub(crate) const fn new(now: i64) -> Self {
        Self {
            urgent: VecDeque::new(),
            own: VecDeque::new(),
            late: VecDeque::new(),
            credit: MOST,
            since: now,
            is_limited: true,
        }
    }

    pub(crate) fn urgent(&mut self, line: Line) {
        self.urgent.push_back(line);
    }

    pub(crate) fn own(&mut self, line: Line, message: Option<u64>) {
        self.own.push_back((line, message));
    }

    pub(crate) fn late(&mut self, line: Line) {
        self.late.push_back(line);
    }

    /// Removes the parts of messages that the user does not want to send anymore.
    pub(crate) fn drop_messages(&mut self, is_dropped: impl Fn(u64) -> bool) {
        self.own.retain(|(_, message)| !message.is_some_and(&is_dropped));
    }

    /// Returns the next line that can be sent now, and the number of its message.
    pub(crate) fn pop(&mut self, now: i64) -> Option<(Line, Option<u64>)> {
        if let Some(line) = self.urgent.pop_front() {
            return Some((line, None));
        }
        self.credit = self.credit_at(now);
        self.since = now;
        if self.is_limited && self.credit < COST {
            return None;
        }
        let line = self.own.pop_front().or_else(|| Some((self.late.pop_front()?, None)))?;
        self.credit -= COST;
        Some(line)
    }

    fn credit_at(&self, now: i64) -> i64 {
        // The clock of the computer can change.
        (self.credit.max(0) + (now - self.since).max(0)).min(MOST)
    }

    /// Returns the time at which the next line can be sent.
    pub(crate) fn next(&self, now: i64) -> Option<i64> {
        if !self.urgent.is_empty() {
            return Some(now);
        }
        if self.own.is_empty() && self.late.is_empty() {
            return None;
        }
        let missing = if self.is_limited { COST - self.credit_at(now) } else { 0 };
        Some(now + missing.max(0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(text: &str) -> Line {
        Line::read(text).unwrap()
    }

    fn sent(outbox: &mut Outbox, now: i64) -> Vec<String> {
        std::iter::from_fn(|| outbox.pop(now)).map(|(line, _)| line.to_string()).collect()
    }

    #[test]
    fn five_lines_are_sent_at_once_and_the_others_every_two_seconds() {
        let mut outbox = Outbox::new(0);
        for number in 0..8 {
            outbox.own(line(&format!("A {number}")), None);
        }
        assert_eq!(sent(&mut outbox, 0).len(), 5);
        assert_eq!(outbox.next(0), Some(2_000));
        assert_eq!(sent(&mut outbox, 1_999).len(), 0);
        assert_eq!(sent(&mut outbox, 2_000), ["A 5"]);
        assert_eq!(sent(&mut outbox, 9_000), ["A 6", "A 7"]);
        assert_eq!(outbox.next(9_000), None);
    }

    #[test]
    fn urgent_lines_have_no_limit_and_requests_wait_for_the_user() {
        let mut outbox = Outbox::new(0);
        outbox.late(line("LATE"));
        outbox.own(line("OWN"), Some(1));
        outbox.own(line("GONE"), Some(2));
        outbox.urgent(line("PONG"));
        outbox.drop_messages(|message| message == 2);
        assert_eq!(outbox.next(0), Some(0));
        assert_eq!(sent(&mut outbox, 0), ["PONG", "OWN", "LATE"]);
    }

    #[test]
    fn a_server_with_its_own_limit_receives_all_lines() {
        let mut outbox = Outbox::new(0);
        outbox.is_limited = false;
        (0..50).for_each(|_| outbox.own(line("A"), None));
        assert_eq!(sent(&mut outbox, 0).len(), 50);
    }

    #[test]
    fn a_clock_that_goes_back_does_not_stop_the_messages() {
        let mut outbox = Outbox::new(1_000_000);
        (0..6).for_each(|_| outbox.own(line("A"), None));
        assert_eq!(sent(&mut outbox, 0).len(), 5);
        assert_eq!(sent(&mut outbox, 2_000).len(), 1);
    }
}
