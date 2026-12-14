//! The two clock readings servo needs: a log timestamp and today's date.
//!
//! Both come from `jiff` rather than from arithmetic on `SystemTime`, because a
//! calendar is not something to hand-roll: leap days, leap seconds, and the
//! difference between a date and an instant are exactly where a hand-written
//! formatter stops being right.

use std::time::SystemTime;

/// RFC 3339 UTC with millisecond precision, the only timestamp shape the log
/// stores.
///
/// A reading outside the range a timestamp can represent falls back to the
/// epoch, which keeps this total rather than fallible at the one place that
/// stamps every event. The wall clock cannot produce one.
#[must_use]
pub fn rfc3339_millis(time: SystemTime) -> String {
    let instant = jiff::Timestamp::try_from(time).unwrap_or(jiff::Timestamp::UNIX_EPOCH);
    format!("{}", instant.strftime("%Y-%m-%dT%H:%M:%S%.3fZ"))
}

/// The current instant, stamped the way the log stores it.
#[must_use]
pub(crate) fn utc_now() -> String {
    rfc3339_millis(SystemTime::now())
}

/// The local calendar date an instant falls on, `YYYY-MM-DD`.
#[must_use]
pub(crate) fn local_date(time: SystemTime) -> String {
    let instant = jiff::Timestamp::try_from(time).unwrap_or(jiff::Timestamp::UNIX_EPOCH);
    let zoned = instant.to_zoned_datetime(jiff::tz::TimeZone::system());
    format!("{}", zoned.strftime("%Y-%m-%d"))
}

/// The next local midnight as an RFC 3339 UTC timestamp with milliseconds.
#[must_use]
pub(crate) fn next_local_midnight() -> String {
    let zoned = jiff::ZonedDateTime::now();
    let next = zoned
        .tomorrow()
        .and_then(|tomorrow| tomorrow.start_of_day())
        .map_or_else(
            |_| jiff::Timestamp::UNIX_EPOCH,
            |midnight| midnight.timestamp(),
        );
    format!("{}", next.strftime("%Y-%m-%dT%H:%M:%S%.3fZ"))
}

/// Today's date in the local zone, as the prompt states it: `2026-12-09`.
///
/// The model is told the date so it can reason about "today" in a task; the
/// person running servo reads it in their own zone, not in UTC.
#[must_use]
pub fn today() -> String {
    format!("{}", jiff::ZonedDateTime::now().strftime("%Y-%m-%d"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, UNIX_EPOCH};

    #[test]
    fn the_timestamp_shape_is_pinned() {
        assert_eq!(rfc3339_millis(UNIX_EPOCH), "1970-01-01T00:00:00.000Z");
        let later = rfc3339_millis(UNIX_EPOCH + Duration::from_millis(1_771_000_000_123));
        assert_eq!(later, "2026-02-13T16:26:40.123Z");
    }

    #[test]
    fn leap_days_and_year_boundaries_land_on_the_right_date() {
        // 2024-02-29 and the last second of 2023 in UTC.
        let leap = UNIX_EPOCH + Duration::from_secs(1_709_164_800);
        assert_eq!(rfc3339_millis(leap), "2024-02-29T00:00:00.000Z");
        let boundary = UNIX_EPOCH + Duration::from_secs(1_704_067_199);
        assert_eq!(rfc3339_millis(boundary), "2023-12-31T23:59:59.000Z");
    }

    #[test]
    fn a_pre_epoch_reading_keeps_its_own_date() {
        let before = UNIX_EPOCH - Duration::from_secs(60);
        assert_eq!(rfc3339_millis(before), "1969-12-31T23:59:00.000Z");
    }

    #[test]
    fn today_is_a_plain_calendar_date() {
        let today = today();
        assert_eq!(today.len(), 10, "{today}");
        assert_eq!(today.as_bytes()[4], b'-', "{today}");
        assert_eq!(today.as_bytes()[7], b'-', "{today}");
    }
}
