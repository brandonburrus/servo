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
