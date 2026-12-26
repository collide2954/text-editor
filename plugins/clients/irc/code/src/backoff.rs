/// The delay before each new connection, which doubles after each failure.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Backoff {
    next: i64,
}

impl Backoff {
    /// The first delay in milliseconds. It is long enough for servers that refuse a client that
    /// connects too often.
    const FIRST: i64 = 4_000;
    const LONGEST: i64 = 5 * 60 * 1_000;

    pub(crate) const fn new() -> Self {
        Self { next: Self::FIRST }
    }

    /// Returns the delay after a failure.
    pub(crate) fn after_failure(&mut self) -> i64 {
        let delay = self.next;
        self.next = (delay * 2).min(Self::LONGEST);
        delay
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_delay_doubles_up_to_five_minutes() {
        let mut backoff = Backoff::new();
        let delays: Vec<_> = (0..9).map(|_| backoff.after_failure() / 1_000).collect();
        assert_eq!(delays, [4, 8, 16, 32, 64, 128, 256, 300, 300]);
    }
}
