//! The clock reading servo needs: a log timestamp.
//!
//! It comes from `jiff` rather than from arithmetic on `SystemTime`, because a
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

/// The instant a log timestamp names, as a clock here shows it: `18:22:26`.
#[must_use]
pub(crate) fn local_clock(ts: &str) -> Option<String> {
    let instant: jiff::Timestamp = ts.parse().ok()?;
    let zoned = instant.to_zoned_datetime(jiff::tz::TimeZone::system());
    Some(format!("{}", zoned.strftime("%H:%M:%S")))
}

/// `seconds` since the Unix epoch as somebody here says it: `14:00` within a day, and with
/// the date after that.
#[must_use]
pub(crate) fn local_moment(seconds: u64) -> Option<String> {
    let instant = jiff::Timestamp::from_second(i64::try_from(seconds).ok()?).ok()?;
    let zoned = instant.to_zoned_datetime(jiff::tz::TimeZone::system());
    let is_near = seconds.saturating_mul(1000) < now_ms().saturating_add(24 * 60 * 60 * 1000);
    let spelled = if is_near { "%H:%M" } else { "%H:%M on %B %-d" };
    Some(format!("{}", zoned.strftime(spelled)))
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

#[cfg(test)]
mod tests;
