use super::*;
use servo_agent_core::DiscardEvents;

fn start(permissions: bool) -> Result<Option<Arc<Dispatcher>>, Fail> {
    build_dispatcher(
        &Socket::Start,
        None,
        &[],
        &Emitter::new(Arc::new(DiscardEvents)),
        None,
        permissions,
    )
}

#[test]
fn a_session_that_hosts_no_commands_starts_no_dispatcher() {
    assert!(matches!(start(false), Ok(None)));
}

/// A nested run asks over the socket what it may do, so a session with
/// permissions has one whatever it hosts.
#[tokio::test]
async fn a_session_with_permissions_can_be_asked_for_them() {
    assert!(matches!(start(true), Ok(Some(_))));
}
