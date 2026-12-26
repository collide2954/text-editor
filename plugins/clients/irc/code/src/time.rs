//! The times of the tag `time`, in milliseconds since 1970 in UTC.

const DAY: i64 = 24 * 60 * 60 * 1000;

/// Reads a time such as `2026-12-25T14:02:00.123Z`.
pub fn read(text: &str) -> Option<i64> {
    let (date, time) = text.strip_suffix('Z')?.split_once('T')?;
    let mut date = date.splitn(3, '-').map(number);
    let (year, month, day) = (date.next()??, date.next()??, date.next()??);
    let (time, fraction) = time.split_once('.').unwrap_or((time, ""));
    let mut time = time.splitn(3, ':').map(number);
    let (hour, minute, second) = (time.next()??, time.next()??, time.next()??);
    let is_valid = (1970..10_000).contains(&year)
        && (1..=12).contains(&month)
        && (1..=31).contains(&day)
        && hour < 24
        && minute < 60
        && second <= 60;
    // Only the first three digits count, and missing digits are zeros.
    let digits: String = fraction.chars().chain("000".chars()).take(3).collect();
    let second = ((hour * 60 + minute) * 60 + second) * 1000 + number(&digits)?;
    is_valid.then(|| days(year, month, day) * DAY + second)
}

/// Returns the time in the format of [`read`].
pub fn written(time: i64) -> String {
    let (year, month, day) = date(time.div_euclid(DAY));
    let rest = time.rem_euclid(DAY);
    let (second, fraction) = (rest / 1000, rest % 1000);
    let (hour, minute, second) = (second / 3600, second / 60 % 60, second % 60);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{fraction:03}Z")
}

fn number(text: &str) -> Option<i64> {
    text.bytes().all(|byte| byte.is_ascii_digit()).then(|| text.parse().ok())?
}

/// Returns the days since 1970. The year starts in March for the calculation, so that the leap day
/// is its last day.
const fn days(year: i64, month: i64, day: i64) -> i64 {
    let year = if month > 2 { year } else { year - 1 };
    let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    year * 365 + year.div_euclid(4) - year.div_euclid(100) + year.div_euclid(400) + day_of_year
        - 719_468
}

/// Returns the year, the month and the day of a number of days since 1970.
const fn date(days: i64) -> (i64, i64, i64) {
    const ERA: i64 = 146_097;
    let days = days + 719_468;
    let of_era = days.rem_euclid(ERA);
    let year_of_era = (of_era - of_era / 1460 + of_era / 36_524 - of_era / (ERA - 1)) / 365;
    let day_of_year = of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month + 2) / 5 + 1;
    let month = if month < 10 { month + 3 } else { month - 9 };
    let year = year_of_era + days.div_euclid(ERA) * 400;
    (if month > 2 { year } else { year + 1 }, month, day)
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn a_time_is_read_with_and_without_a_fraction() {
        assert_eq!(read("1970-01-02T00:00:01.5Z"), Some(DAY + 1500));
        assert_eq!(read("2026-12-25T14:02:00Z"), Some(1_798_207_320_000));
        assert_eq!(read("2026-12-25T14:02:00.123456Z"), Some(1_798_207_320_123));
        for text in [
            "",
            "Z",
            "T",
            "2026-12-25",
            "2026-13-25T14:02:00Z",
            "2026-12-25T14:02Z",
            "+026-12-25T14:02:00Z",
            "2026-12-25T14:02:00.xZ",
            "2026-12-25T24:02:00Z",
            "*",
        ] {
            assert_eq!(read(text), None, "{text}");
        }
    }

    proptest! {
        #[test]
        fn a_time_is_that_of_another_implementation(time in 0..253_402_300_800_000_i64) {
            let other = jiff::Timestamp::from_millisecond(time).unwrap();
            prop_assert_eq!(written(time), format!("{other:.3}"));
            prop_assert_eq!(read(&written(time)), Some(time));
        }

        #[test]
        fn no_text_causes_a_panic(text in "[0-9TZ:.-]{0,30}|\\PC{0,30}") {
            let _ = read(&text);
        }
    }
}
