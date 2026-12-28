//! Days, as the page says them.

use jiff::Timestamp;
use jiff::civil::Date;
use jiff::tz::TimeZone;

pub(crate) fn today() -> Date {
    jiff::ZonedDateTime::now().date()
}

/// `date` in a few letters, with the year when it is not that of `today`.
fn short(date: Date, today: Date) -> String {
    let format = match date.year() == today.year() {
        true => "%b %-d",
        false => "%b %-d, %Y",
    };
    date.strftime(format).to_string()
}

/// The day of `at`, in seconds since the epoch.
pub(crate) fn of(at: i64, today: Date) -> String {
    match Timestamp::from_second(at) {
        Ok(at) => short(at.to_zoned_datetime(TimeZone::system()).date(), today),
        Err(_) => "an unknown day".to_owned(),
    }
}

/// A day as a note has it, or what the note has in its place.
pub(crate) fn written(saved: &str, today: Date) -> String {
    match saved.parse::<Date>() {
        Ok(date) => short(date, today),
        Err(_) => saved.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_day_is_said_in_a_few_letters() {
        let today = Date::constant(2026, 12, 28);
        assert_eq!(written("2026-12-07", today), "Dec 7");
        assert_eq!(written("2025-12-07", today), "Dec 7, 2025");
        assert_eq!(written("last week", today), "last week");
        assert_eq!(of(1_766_000_000, today).len(), "Dec 17, 2025".len());
        assert_eq!(of(i64::MAX, today), "an unknown day");
    }
}
