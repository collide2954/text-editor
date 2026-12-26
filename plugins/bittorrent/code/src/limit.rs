//! Speeds: how fast the content moves, and how fast it can move.

use std::time::Duration;

/// The time that a measured speed is about.
const WINDOW: f64 = 5.0;

/// The speed of the last seconds.
#[derive(Clone, Copy, Debug, Default)]
pub struct Rate {
    /// Bytes for each second.
    speed: f64,
    last: Duration,
}

impl Rate {
    fn fade(&mut self, now: Duration) {
        let passed = now.saturating_sub(self.last).as_secs_f64();
        self.speed *= (-passed / WINDOW).exp();
        self.last = self.last.max(now);
    }

    #[expect(clippy::cast_precision_loss, reason = "a speed is not exact")]
    pub fn add(&mut self, bytes: u64, now: Duration) {
        self.fade(now);
        self.speed += bytes as f64 / WINDOW;
    }

    /// Returns the bytes for each second, or 0 when the last ones are too long ago.
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "never negative")]
    pub fn get(mut self, now: Duration) -> u64 {
        let is_still = now.saturating_sub(self.last).as_secs_f64() > 2.0 * WINDOW;
        self.fade(now);
        if is_still { 0 } else { self.speed as u64 }
    }
}

/// Lets a number of bytes pass in each second.
#[derive(Clone, Copy, Debug, Default)]
pub struct Bucket {
    /// Bytes for each second, or `None` without a limit.
    limit: Option<u64>,
    /// The time when the next bytes can pass.
    ready: Duration,
}

/// The time without traffic that a limit makes up for.
const REST: Duration = Duration::from_millis(500);

impl Bucket {
    pub fn set_limit(&mut self, limit: Option<u64>) {
        *self = Self { limit: limit.map(|limit| limit.max(1)), ready: Duration::ZERO };
    }

    pub const fn limit(&self) -> Option<u64> {
        self.limit
    }

    /// Whether something can pass now. If not, `wait` is the time when it can.
    pub fn is_open(&self, now: Duration) -> bool {
        self.limit.is_none() || self.ready <= now
    }

    /// Returns the time when something can pass, if that is later than now.
    pub fn wait(&self, now: Duration) -> Option<Duration> {
        (!self.is_open(now)).then_some(self.ready)
    }

    /// Counts bytes. More than the limit can pass at once, which makes the next pause longer.
    #[expect(clippy::cast_precision_loss, reason = "a speed is not exact")]
    pub fn take(&mut self, bytes: u64, now: Duration) {
        if let Some(limit) = self.limit {
            let time = Duration::from_secs_f64(bytes as f64 / limit as f64);
            self.ready = self.ready.max(now.saturating_sub(REST)).saturating_add(time);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: Duration = Duration::from_secs(1);

    #[test]
    fn the_speed_follows_the_traffic() {
        let mut rate = Rate::default();
        for step in 0..300 {
            rate.add(10_000, SECOND * step / 10);
        }
        let speed = rate.get(SECOND * 30);
        assert!((90_000..110_000).contains(&speed), "{speed}");
        assert_eq!(rate.get(SECOND * 300), 0);
    }

    #[test]
    fn a_limit_holds_over_time() {
        let mut bucket = Bucket::default();
        assert!(bucket.is_open(Duration::ZERO));
        bucket.set_limit(Some(100_000));
        let (mut now, mut passed) = (SECOND * 50, 0);
        while now < SECOND * 60 {
            if bucket.is_open(now) {
                bucket.take(16_384, now);
                passed += 16_384;
            } else {
                assert!(bucket.wait(now).is_some_and(|ready| ready > now));
            }
            now += SECOND / 100;
        }
        assert!((950_000..1_100_000).contains(&passed), "{passed}");
        bucket.set_limit(None);
        assert_eq!(bucket.wait(now), None);
    }
}
