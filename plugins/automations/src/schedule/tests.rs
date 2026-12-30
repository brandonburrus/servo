use jiff::ZonedDateTime;
use proptest::prelude::*;

use super::{Schedule, duration, spelled};
use std::time::Duration;

fn at(text: &str) -> ZonedDateTime {
    text.parse().expect("a time with its zone")
}

fn next(schedule: &Schedule, after: &str) -> String {
    let after = at(after);
    schedule.next(after.timestamp(), &after).map_or_else(
        || "none".to_owned(),
        |at| at.strftime("%F %H:%M %z").to_string(),
    )
}

fn cron(line: &str) -> Schedule {
    Schedule::cron(line).expect("a cron line")
}

#[test]
fn a_cron_line_finds_its_next_time() {
    let morning = "2026-12-28T08:30:00+01:00[Europe/Berlin]"; // a Monday
    for (line, expected) in [
        ("0 9 * * 1-5", "2026-12-28 09:00 +0100"),
        ("30 8 * * *", "2026-12-29 08:30 +0100"),
        ("*/20 * * * *", "2026-12-28 08:40 +0100"),
        ("5/25 8 * * *", "2026-12-28 08:55 +0100"),
        ("0 9 * * sat,SUN", "2027-01-02 09:00 +0100"),
        ("0 9 * * 7", "2027-01-03 09:00 +0100"),
        ("0 0 1 jan-mar *", "2027-01-01 00:00 +0100"),
        ("0 0 29 2 *", "2028-02-29 00:00 +0100"),
        // Either of the two days is enough.
        ("0 9 1 * 3", "2026-12-30 09:00 +0100"),
        // Both have to fit here, because one of them says `*`.
        ("0 9 */2 * 3", "2027-01-13 09:00 +0100"),
    ] {
        assert_eq!(next(&cron(line), morning), expected, "{line}");
    }
}

#[test]
fn a_cron_line_that_cannot_be_read_names_its_field() {
    for (line, expected) in [
        ("0 9 * *", "needs five fields"),
        ("60 9 * * *", "its minute cannot be 60"),
        ("0 24 * * *", "its hour cannot be 24"),
        ("0 9 0 * *", "its day of the month cannot be 0"),
        ("0 9 * foo *", "its month cannot be foo"),
        ("0 9 * * 5-1", "its weekday cannot be 5-1"),
        ("*/0 9 * * *", "its minute cannot be */0"),
        ("+5 9 * * *", "its minute cannot be +5"),
        ("0 9 30 2 *", "on no day of any year"),
    ] {
        let error = Schedule::cron(line).expect_err(line);
        assert!(error.contains(expected), "{line}: {error}");
    }
}

#[test]
fn a_time_that_the_clock_skips_runs_once_and_later() {
    // At 02:00 the clock goes to 03:00.
    let night = "2027-03-28T01:00:00+01:00[Europe/Berlin]";
    assert_eq!(next(&cron("30 2 * * *"), night), "2027-03-28 03:30 +0200");
    let after = "2027-03-28T03:10:00+02:00[Europe/Berlin]";
    assert_eq!(next(&cron("30 2 * * *"), after), "2027-03-28 03:30 +0200");
    let done = "2027-03-28T03:30:00+02:00[Europe/Berlin]";
    assert_eq!(next(&cron("30 2 * * *"), done), "2027-03-29 02:30 +0200");
}

#[test]
fn a_time_that_comes_twice_runs_the_first_time() {
    // At 03:00 the clock goes back to 02:00.
    let night = "2027-10-31T01:00:00+02:00[Europe/Berlin]";
    assert_eq!(next(&cron("30 2 * * *"), night), "2027-10-31 02:30 +0200");
    let done = "2027-10-31T02:30:00+02:00[Europe/Berlin]";
    assert_eq!(next(&cron("30 2 * * *"), done), "2027-11-01 02:30 +0100");
}

#[test]
fn every_counts_from_when_it_was_turned_on() {
    let every = Schedule::every("2h").expect("a time");
    let since = at("2026-12-28T08:17:00+00:00[UTC]");
    let soon = every.next(since.timestamp(), &since).expect("a time");
    assert_eq!(soon, at("2026-12-28T10:17:00+00:00[UTC]"));
    let later = at("2026-12-28T13:00:00+00:00[UTC]");
    let soon = every.next(since.timestamp(), &later).expect("a time");
    assert_eq!(soon, at("2026-12-28T14:17:00+00:00[UTC]"));
    assert!(Schedule::every("4m").is_err());
    assert!(Schedule::every("often").is_err());
}

#[test]
fn once_has_one_time() {
    let once = Schedule::once("2027-01-04T09:00").expect("a time");
    assert_eq!(
        next(&once, "2026-12-28T08:00:00+00:00[UTC]"),
        "2027-01-04 09:00 +0000"
    );
    assert_eq!(next(&once, "2027-01-04T09:00:00+00:00[UTC]"), "none");
    assert!(Schedule::once("tomorrow").is_err());
}

#[test]
fn what_was_missed_is_the_last_time_and_whether_there_were_others() {
    let now = at("2026-12-28T08:00:00+00:00[UTC]");
    let slept = at("2026-12-25T08:00:00+00:00[UTC]");
    let (last, others) = cron("0 7 * * *")
        .due(slept.timestamp(), &slept, &now)
        .expect("three were missed");
    assert_eq!((last, others), (at("2026-12-28T07:00:00+00:00[UTC]"), true));

    let every = Schedule::every("1h").expect("a time");
    let (last, others) = every
        .due(slept.timestamp(), &slept, &now)
        .expect("many were missed");
    assert_eq!((last, others), (now.clone(), true));

    let recent = at("2026-12-28T06:30:00+00:00[UTC]");
    let (_, others) = cron("0 7 * * *")
        .due(recent.timestamp(), &recent, &now)
        .expect("one was missed");
    assert!(!others);
    assert_eq!(
        cron("0 9 * * *").due(recent.timestamp(), &recent, &now),
        None
    );
}

#[test]
fn a_schedule_is_said_in_words() {
    for (line, expected) in [
        ("0 9 * * *", "Every day at 09:00"),
        ("0 9 * * 1-5", "Monday to Friday at 09:00"),
        (
            "0 9,17 * * 0,1",
            "Every Monday and Sunday at 09:00 and 17:00",
        ),
        ("0 * * * *", "Every day every hour"),
        ("*/5 * * * *", "By the cron line */5 * * * *"),
        ("0 9 1 * *", "By the cron line 0 9 1 * *"),
        // It runs on a day that fits either field, and every day fits one.
        ("0 9 1-31 * 1", "Every day at 09:00"),
        ("0 9 1 * 0-6", "Every day at 09:00"),
        ("0 9 1 * 1", "By the cron line 0 9 1 * 1"),
    ] {
        assert_eq!(cron(line).words(), expected, "{line}");
    }
    let every = Schedule::every("90m").expect("a time");
    assert_eq!(every.words(), "Every 90 minutes");
    let once = Schedule::once("2027-01-04T09:00").expect("a time");
    assert_eq!(once.words(), "Once, on January 4, 2027 at 09:00");
}

#[test]
fn a_length_of_time_has_one_unit() {
    assert_eq!(duration("90s"), Some(Duration::from_secs(90)));
    assert_eq!(duration("1d"), Some(Duration::from_secs(86_400)));
    for wrong in [
        "",
        "h",
        "0m",
        "-1h",
        "1.5h",
        "10",
        "1w",
        "99999999999d",
        "1é",
    ] {
        assert_eq!(duration(wrong), None, "{wrong}");
    }
    assert_eq!(spelled(Duration::from_secs(3_600)), "1 hour");
    assert_eq!(spelled(Duration::from_secs(90)), "90 seconds");
}

proptest! {
    #[test]
    fn the_next_time_is_always_later(line in "(\\*|[0-5]?[0-9]) (\\*|1?[0-9]) \\* \\* (\\*|[0-7])", minute in 0i64..60 * 24 * 400) {
        let schedule = cron(&line);
        let start = at("2026-12-28T00:00:00+01:00[Europe/Berlin]");
        let after = start.checked_add(jiff::SignedDuration::from_mins(minute)).expect("in range");
        let next = schedule.next(after.timestamp(), &after).expect("there is one");
        prop_assert!(next > after);
    }
}
