use std::sync::Arc;

use crossterm::event::Event as Input;
use servo_agent_plugin_sdk::{
    AttentionKind, Event, Notifications, NotifyMethod, OwnerNotices, SessionHandle,
    TransientPayload,
};

use super::super::tests::{Taking, attended};
use super::*;
use crate::notify::Known;
use crate::surface::Signals;
use crate::terminal::Keyboard;

const NEEDS_YOU: &str = "\x1b]777;notify;Servo;Needs you: question\x1b\\";

fn says(kind: AttentionKind, line: &str, work_ms: Option<u64>) -> StreamItem {
    StreamItem::Event {
        event: Box::new(Event::transient(TransientPayload::Attention {
            kind,
            line: line.to_owned(),
            work_ms,
            agents: Some(0),
        })),
        queued_at_unix_us: None,
    }
}

fn asks() -> StreamItem {
    says(AttentionKind::NeedsYou, "Needs you: question", None)
}

/// Have the terminal of `attended`, which is Ghostty, report whether it is in front.
fn in_front(attended: &Attended<'_>, is: bool) {
    attended.shared.is_in(Known::Ghostty);
    let report = if is {
        Input::FocusGained
    } else {
        Input::FocusLost
    };
    let mut presence = attended.shared.presence();
    presence.heard(&report, false, Instant::now());
}

#[tokio::test]
async fn whoever_is_elsewhere_is_told_and_whoever_is_here_is_not() {
    let mut session: Arc<dyn SessionHandle> = Taking::named("original");
    let mut attended = attended(&mut session, Signals::none());
    in_front(&attended, true);
    attended.take_in(asks());
    assert_eq!(attended.shared.told(), [""; 0]);
    // What they saw then is not told once they leave.
    in_front(&attended, false);
    attended.tick();
    assert_eq!(attended.shared.told(), [""; 0]);

    attended.take_in(asks());
    assert_eq!(attended.shared.told(), [NEEDS_YOU]);
}

#[tokio::test]
async fn what_comes_close_together_waits_until_the_person_is_back() {
    let mut session: Arc<dyn SessionHandle> = Taking::named("original");
    let mut attended = attended(&mut session, Signals::none());
    in_front(&attended, false);
    attended.take_in(asks());
    attended.take_in(says(AttentionKind::Error, "Stopped: error", None));
    attended.tick();
    assert_eq!(attended.shared.told(), [NEEDS_YOU]);
    in_front(&attended, true);
    attended.tick();
    let later = Instant::now() + OwnerNotices::APART * 2;
    assert_eq!(attended.shown.notices.due(later), None);
}

/// A session that takes the place of another was told nothing yet, and has nothing to tell.
#[tokio::test]
async fn the_next_session_is_told_that_nobody_looks_at_it() {
    let (first, next) = (Taking::named("first"), Taking::named("next"));
    let mut session: Arc<dyn SessionHandle> = Arc::clone(&first) as _;
    let mut attended = attended(&mut session, Signals::none());
    in_front(&attended, false);
    attended.take_in(asks());
    attended.take_in(says(AttentionKind::Error, "Stopped: error", None));
    attended.tick();
    let told = |session: &Taking| session.in_view.lock().expect("not poisoned").clone();
    assert_eq!(told(&first), [false]);

    let app = crate::app::App::new("a/model".to_owned(), crate::history::History::at(None));
    let says_nothing = Box::pin(futures::stream::pending());
    attended.shows(Arc::clone(&next) as _, app, says_nothing);
    attended.tick();
    assert_eq!(told(&next), [false]);
    let later = Instant::now() + OwnerNotices::APART * 2;
    assert_eq!(attended.shown.notices.due(later), None);
}

#[tokio::test]
async fn only_what_was_asked_for_is_told() {
    let mut session: Arc<dyn SessionHandle> = Taking::named("original");
    let mut attended = attended(&mut session, Signals::none());
    in_front(&attended, false);
    attended.shared.app().notifications = Notifications::default()
        .with_needs_you(false)
        .with_min_work_s(60);
    let finished = |ms| says(AttentionKind::Finished, "Finished in 59s", Some(ms));
    attended.take_in(asks());
    attended.take_in(finished(59_999));
    assert_eq!(attended.shared.told(), [""; 0]);

    attended.shared.app().notifications.method = NotifyMethod::Bell;
    attended.take_in(finished(60_000));
    assert_eq!(attended.shared.told(), ["\x07"]);
}

/// The session may still be opening when they leave, and the terminal says it once.
#[tokio::test]
async fn a_report_from_before_the_session_was_open_counts() {
    let mut session: Arc<dyn SessionHandle> = Taking::named("original");
    let attended = attended(&mut session, Signals::none());
    let keys = futures::stream::iter([Ok(Input::FocusLost)]);
    let keys = Keyboard::reading(Some(Box::pin(keys)));
    attended.shared.read_with(keys);
    assert!(!attended.shared.away(Instant::now()));
    assert_eq!(attended.shared.next_key().await, Some(Input::FocusLost));
    assert!(attended.shared.away(Instant::now()));
}
