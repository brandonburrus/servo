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

/// The instant a log timestamp names, in milliseconds since the Unix epoch.
#[must_use]
pub(crate) fn millis_of(ts: &str) -> Option<u64> {
    let instant: jiff::Timestamp = ts.parse().ok()?;
    u64::try_from(instant.as_millisecond()).ok()
}

/// Now, in milliseconds since the Unix epoch.
#[must_use]
pub(crate) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |since| {
            u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
        })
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
mod tests;
