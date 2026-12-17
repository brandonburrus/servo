//! How the transcript a model is sent is shaped from the session's record.

use crate::protocol::{Message, SessionSnapshot};

/// The id of the host's default context policy.
pub const IDENTITY_CONTEXT_POLICY_ID: &str = "identity";

/// The host-selected view of a session's transcript.
///
/// Policies are registered by plugins and selected internally by the host; there
/// is no `context.policy` config key and the loop itself never changes.
pub trait ContextPolicy: Send + Sync {
    /// The id this policy is known by.
    fn id(&self) -> &str;

    /// The messages to send for this snapshot.
    fn view(&self, snapshot: &SessionSnapshot) -> Vec<Message>;
}

/// The default policy: every recorded message, unchanged.
#[derive(Clone, Copy, Debug, Default)]
pub struct IdentityContextPolicy;

impl ContextPolicy for IdentityContextPolicy {
    fn id(&self) -> &str {
        IDENTITY_CONTEXT_POLICY_ID
    }

    fn view(&self, snapshot: &SessionSnapshot) -> Vec<Message> {
        snapshot.messages.clone()
    }
}
