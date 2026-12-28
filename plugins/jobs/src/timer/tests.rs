use std::path::Path;
use std::sync::Arc;

use super::*;
use crate::stubs::StubSession;

#[test]
fn what_is_left_is_said_in_minutes_that_have_begun() {
    for (seconds, says) in [
        (0, "1m"),
        (59, "1m"),
        (60, "1m"),
        (61, "2m"),
        (3_600, "1h"),
        (5_400, "1h 30m"),
        (86_400, "24h"),
    ] {
        assert_eq!(minutes(Duration::from_secs(seconds)), says, "{seconds}");
    }
}

#[test]
fn the_readout_follows_the_wake_of_the_session_that_is_shown() {
    let (session, fake) = StubSession::new(Path::new("/nowhere"));
    let readout = Readout::default();
    let env = PromptAdornmentEnv::new("/", "m");
    assert!(readout.render(&env).is_none(), "nothing is shown yet");
    readout.shown(&*session);
    assert!(readout.render(&env).is_none(), "no wake");
    *fake.timer.lock().unwrap() = Some(WakeTimer::new(Duration::from_secs(600), now_ms()));
    let said: String = readout
        .render(&env)
        .unwrap()
        .into_iter()
        .map(|span| span.text)
        .collect();
    assert_eq!(said, "Wake: 10m");
    let weak = Arc::downgrade(&fake);
    drop((session, fake));
    assert!(weak.upgrade().is_none(), "it holds no session");
    assert!(readout.render(&env).is_none());
}
