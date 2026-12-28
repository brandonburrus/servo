use std::time::{Duration, Instant};

use super::{Notifications, NotifyMethod, OwnerNotice, OwnerNotices};
use crate::attention::AttentionKind;
use crate::protocol::{NoticeKind, TransientPayload};

const SECOND: Duration = Duration::from_secs(1);

fn told(kind: AttentionKind, line: &str) -> OwnerNotice {
    OwnerNotice {
        kind,
        line: line.to_owned(),
    }
}

fn permission() -> OwnerNotice {
    told(AttentionKind::NeedsYou, "Needs you: permission")
}

fn error() -> OwnerNotice {
    told(AttentionKind::Error, "Stopped: error")
}

fn finished() -> OwnerNotice {
    told(AttentionKind::Finished, "Finished in 4m 12s")
}

fn attention(kind: AttentionKind, work_ms: Option<u64>, agents: Option<usize>) -> TransientPayload {
    TransientPayload::Attention {
        kind,
        line: "the line".to_owned(),
        work_ms,
        agents,
    }
}

#[test]
fn what_stops_or_waits_is_always_worth_one_and_the_end_of_work_when_it_was_long() {
    let worth = |payload| OwnerNotice::of(&payload, OwnerNotice::MIN_WORK);
    for kind in [AttentionKind::NeedsYou, AttentionKind::Error] {
        assert_eq!(
            worth(attention(kind.clone(), None, None)),
            Some(told(kind, "the line"))
        );
    }
    for (work_ms, agents, is) in [
        (29_999, 0, false),
        (30_000, 0, true),
        (10, 1, true),
        (0, 0, false),
    ] {
        let payload = attention(AttentionKind::Finished, Some(work_ms), Some(agents));
        assert_eq!(
            worth(payload).is_some(),
            is,
            "{work_ms} ms, {agents} agents"
        );
    }
    // What says neither is news and not the end of work.
    assert!(worth(attention(AttentionKind::Finished, None, None)).is_some());
}

#[test]
fn what_is_not_known_or_not_for_the_owner_is_worth_none() {
    let unknown = AttentionKind::new("limit_near");
    let payload = attention(unknown, Some(90_000), Some(3));
    assert_eq!(OwnerNotice::of(&payload, Duration::ZERO), None);
    let progress = TransientPayload::Progress {
        kind: NoticeKind::new("compaction"),
        message: "at work".to_owned(),
    };
    assert_eq!(OwnerNotice::of(&progress, Duration::ZERO), None);
}

#[test]
fn a_heading_is_one_short_line_that_hides_nothing() {
    let heading = |title: &str| OwnerNotice::heading(Some(title));
    assert_eq!(heading("Billing export"), "Billing export");
    assert_eq!(
        heading(" two\nlines\u{2028}and\u{1b}[31m red\u{202e}\u{200b} "),
        "two lines and red"
    );
    assert_eq!(heading(&"x".repeat(80)), "x".repeat(80));
    assert_eq!(heading(&"é".repeat(81)), format!("{}…", "é".repeat(79)));
    assert_eq!(heading("\u{200b}\n"), "Servo");
    assert_eq!(OwnerNotice::heading(None), "Servo");
}

#[test]
fn the_first_is_shown_at_once_and_the_next_after_a_while() {
    let start = Instant::now();
    let mut notices = OwnerNotices::default();
    assert_eq!(notices.due(start), None);
    assert_eq!(notices.take_in(error(), start), Some(error()));
    assert_eq!(notices.due(start + 9 * SECOND), None, "it is told once");

    // Long after, the next one is a first again.
    let later = start + 10 * SECOND;
    assert_eq!(notices.take_in(finished(), later), Some(finished()));
}

#[test]
fn what_comes_close_together_becomes_one_that_names_what_needs_the_owner() {
    let start = Instant::now();
    let mut notices = OwnerNotices::default();
    notices.take_in(finished(), start);
    for (after, new) in [(1, error()), (2, permission()), (3, finished())] {
        assert_eq!(notices.take_in(new, start + after * SECOND), None);
    }
    let almost = start + OwnerNotices::APART - Duration::from_millis(1);
    assert_eq!(notices.due(almost), None);
    let due = start + OwnerNotices::APART;
    assert_eq!(notices.due(due), Some(permission()));

    // That one keeps the next ones back as the first did. Without a need it is the latest.
    assert_eq!(notices.take_in(error(), due + SECOND), None);
    assert_eq!(notices.take_in(finished(), due + 2 * SECOND), None);
    assert_eq!(notices.due(due + OwnerNotices::APART), Some(finished()));
    assert_eq!(notices.due(due + 60 * SECOND), None);
}

#[test]
fn what_the_owner_has_seen_is_not_told_any_more() {
    let start = Instant::now();
    let mut notices = OwnerNotices::default();
    notices.take_in(error(), start);
    notices.take_in(permission(), start + SECOND);
    notices.seen();
    assert_eq!(notices.due(start + 6 * SECOND), None);
}

#[test]
fn an_owner_is_told_of_the_kinds_they_chose() {
    let all = Notifications::default();
    let payload = |kind| attention(kind, Some(30_000), Some(0));
    for (kind, without) in [
        (AttentionKind::NeedsYou, all.with_needs_you(false)),
        (AttentionKind::Error, all.with_error(false)),
        (AttentionKind::Finished, all.with_finished(false)),
        (AttentionKind::Finished, all.with_min_work_s(31)),
    ] {
        let payload = payload(kind.clone());
        assert!(all.notice(&payload).is_some(), "{kind:?}");
        assert_eq!(without.notice(&payload), None, "{kind:?}");
    }
    let unknown = payload(AttentionKind::new("coffee"));
    assert_eq!(all.with_min_work_s(0).notice(&unknown), None);
}

#[test]
fn a_method_is_read_by_the_name_it_is_written_with() {
    for method in NotifyMethod::ALL {
        assert_eq!(NotifyMethod::parse(method.as_str()), Some(method));
        let written = serde_json::to_value(method).expect("it is written");
        assert_eq!(written, method.as_str());
    }
    assert_eq!(NotifyMethod::parse("system"), None);
}
