use super::*;
use servo_agent_core::DiscardEvents;

#[test]
fn a_session_that_hosts_no_commands_starts_no_dispatcher() {
    let started = build_dispatcher(
        &Socket::Start,
        None,
        None,
        &[],
        &Emitter::new(Arc::new(DiscardEvents)),
        None,
    );
    assert!(matches!(started, Ok(None)));
}
