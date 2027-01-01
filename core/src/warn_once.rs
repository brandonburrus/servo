//! The one warning of a process about a log or a trace that cannot be written.

use std::sync::{Mutex, MutexGuard, PoisonError};

use servo_agent_plugin_sdk::SessionId;

/// A warning that is told once in a process, by the session whose log takes it first.
///
/// The commit that tells it can fail, or be under way when the process ends. So a session
/// claims it first, and says then whether it was told.
#[derive(Debug, Default)]
pub(crate) struct WarnOnce(Mutex<State>);

#[derive(Debug, Default, PartialEq, Eq)]
enum State {
    /// There is nothing to warn of.
    #[default]
    Idle,
    Pending,
    /// This session's commit of it is under way.
    Claimed(SessionId),
    Told,
}

impl WarnOnce {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// There is something to warn of now.
    pub(crate) fn arm(&self) {
        let mut state = self.state();
        if *state == State::Idle {
            *state = State::Pending;
        }
    }

    /// Whether the caller is to commit it for `session`, and then to say how that went. The
    /// answer is yes once until then, also for the same session.
    pub(crate) fn claim(&self, session: &SessionId) -> bool {
        let mut state = self.state();
        let is_free = *state == State::Pending;
        if is_free {
            *state = State::Claimed(session.clone());
        }
        is_free
    }

    /// The commit of `session` told it, or failed and leaves it to another.
    pub(crate) fn settle(&self, session: &SessionId, told: bool) {
        let mut state = self.state();
        if matches!(&*state, State::Claimed(by) if by == session) {
            *state = if told { State::Told } else { State::Pending };
        }
    }

    /// Whether the caller is to tell it itself, since the process ends and no session has.
    pub(crate) fn take(&self) -> bool {
        let mut state = self.state();
        let is_free = *state == State::Pending;
        if is_free {
            *state = State::Told;
        }
        is_free
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_session_at_a_time_can_tell_it_and_only_once() {
        let (first, second) = (SessionId::from("01A"), SessionId::from("01B"));
        let warning = WarnOnce::default();
        assert!(!warning.claim(&first), "there is nothing to tell");
        warning.arm();
        assert!(warning.claim(&first));
        assert!(!warning.claim(&first) && !warning.claim(&second));
        warning.settle(&second, true);
        assert!(!warning.claim(&second), "it is the first one's still");

        warning.settle(&first, false);
        assert!(warning.claim(&second), "the first one could not");
        assert!(!warning.take(), "a commit of it is under way");
        warning.settle(&second, true);
        warning.arm();
        assert!(!warning.claim(&first) && !warning.take());
    }

    #[test]
    fn what_no_session_told_is_told_at_the_end() {
        let warning = WarnOnce::default();
        warning.arm();
        assert!(warning.take());
        assert!(!warning.take());
    }
}
