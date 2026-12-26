//! The clock of the computer with the time zone of the user.

use std::cell::RefCell;
use std::fmt;

use jiff::civil::Date;
use jiff::tz::TimeZone;
use jiff::{Timestamp, ToSpan, ZonedDateTime};

/// The time of a message for the user.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Time {
    /// The day, such as `Friday, 25 December 2026`.
    pub day: String,
    /// The hour and the minute, such as `18:02`.
    pub clock: String,
}

/// A clock with the time zone of the user, which formats times for the window.
pub struct Clock {
    zone: RefCell<TimeZone>,
    now: Box<dyn Fn() -> i64>,
}

impl fmt::Debug for Clock {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Clock").field("zone", &self.zone).finish_non_exhaustive()
    }
}

impl Clock {
    pub fn system() -> Self {
        Self::with_milliseconds(|| Timestamp::now().as_millisecond())
    }

    /// Creates a clock from a function that returns the seconds since 1970.
    pub fn new(now: impl Fn() -> i64 + 'static) -> Self {
        Self::with_milliseconds(move || now().saturating_mul(1000))
    }

    /// Creates a clock from a function that returns the milliseconds since 1970.
    pub fn with_milliseconds(now: impl Fn() -> i64 + 'static) -> Self {
        Self { zone: RefCell::new(TimeZone::UTC), now: Box::new(now) }
    }

    /// Changes the time zone. A plugin cannot read the one of this computer, so the editor sends its
    /// name.
    pub fn set_zone(&self, name: &str) {
        self.zone.replace(TimeZone::get(name).unwrap_or(TimeZone::UTC));
    }

    /// Returns the seconds since 1970.
    pub fn now(&self) -> i64 {
        self.millisecond().div_euclid(1000)
    }

    /// Returns the milliseconds since 1970.
    pub fn millisecond(&self) -> i64 {
        (self.now)()
    }

    pub fn time(&self, second: i64) -> Time {
        let time = self.at(second);
        Time {
            day: time.strftime("%A, %-d %B %Y").to_string(),
            clock: time.strftime("%H:%M").to_string(),
        }
    }

    /// Returns the time if it is from today, or else the date. The year follows if it is not the
    /// current one.
    pub fn when(&self, second: i64) -> String {
        let (time, today) = (self.at(second), self.today());
        let form = if time.date() == today {
            "%H:%M"
        } else if time.year() == today.year() {
            "%-d %b"
        } else {
            "%-d %b %Y"
        };
        time.strftime(form).to_string()
    }

    /// Returns the date and the time for a file name.
    pub fn stamp(&self, second: i64) -> String {
        self.at(second).strftime("%Y-%m-%d %H.%M").to_string()
    }

    /// Returns the start of the next day.
    pub fn tomorrow(&self) -> i64 {
        let start = self.today().checked_add(1.day()).ok();
        let start = start.and_then(|day| day.to_zoned_datetime(self.zone.borrow().clone()).ok());
        start.map_or(i64::MAX, |start| start.timestamp().as_second())
    }

    fn today(&self) -> Date {
        self.at(self.now()).date()
    }

    fn at(&self, second: i64) -> ZonedDateTime {
        let time = Timestamp::from_second(second).unwrap_or_default();
        time.to_zoned_datetime(self.zone.borrow().clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Friday, 25 December 2026, 14:02 in Chicago.
    const NOW: i64 = 1_798_228_920;

    fn clock() -> Clock {
        let clock = Clock::new(|| NOW);
        clock.set_zone("America/Chicago");
        clock
    }

    #[test]
    fn a_time_has_the_day_and_the_clock_of_this_computer() {
        let time = clock().time(NOW);
        assert_eq!((time.day.as_str(), time.clock.as_str()), ("Friday, 25 December 2026", "14:02"));
    }

    #[test]
    fn a_list_shows_only_as_much_of_a_time_as_it_needs() {
        let clock = clock();
        let day = 24 * 60 * 60;
        assert_eq!(clock.when(NOW - 60), "14:01");
        assert_eq!(clock.when(NOW - day), "24 Dec");
        assert_eq!(clock.when(NOW - 365 * day), "25 Dec 2025");
    }

    #[test]
    fn a_day_ends_at_midnight() {
        let clock = clock();
        assert_eq!(clock.tomorrow(), NOW + 9 * 60 * 60 + 58 * 60);
        assert_eq!(clock.time(clock.tomorrow()).clock, "00:00");
    }

    #[test]
    fn a_time_outside_of_the_calendar_is_no_panic() {
        assert_eq!(clock().time(i64::MAX).clock, "18:00");
    }
}
