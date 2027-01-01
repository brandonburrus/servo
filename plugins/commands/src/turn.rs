//! Whether a session is in the middle of a turn.

use servo_agent_plugin_sdk::SessionHandle;

/// Whether a turn is in flight, asked of the session and not of the screen.
///
/// The log only gains a turn's reason once it is over, and a turn whose hooks are
/// still running has not committed `turn.started` yet: neither is the question a
/// command is asking. `wait_idle` is: it hands back the turn that ended and stays
/// pending while one runs, so a probe of no duration tells them apart without
/// waiting for the turn to finish.
pub(crate) async fn running(session: &dyn SessionHandle) -> bool {
    tokio::time::timeout(std::time::Duration::ZERO, session.wait_idle())
        .await
        .is_err()
}

#[cfg(test)]
mod tests;
