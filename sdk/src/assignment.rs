//! An agent that works for a plugin of the session that started it, and not for that
//! session itself.
//!
//! The session is told nothing when such an agent ends: its [`Assigner`] is. While it
//! works, a command that runs inside the agent's session reaches the same assigner
//! through [`SessionRef::assignment`](crate::SessionRef::assignment), which is how it
//! hands back what it was asked for.

use std::fmt;
use std::ops::Deref;
use std::sync::Arc;

use async_trait::async_trait;

use crate::{AgentOutcome, Attachment, Invocation};

/// What an agent works for.
///
/// An implementation is held as long as the agent is known, which can be longer than
/// the work it belongs to. So it should hold what it reports to weakly.
#[async_trait]
pub trait Assigner: Send + Sync {
    /// How the agent is to end, as the last thing its prompt says, in place of what an
    /// agent is told about its last message. `None` leaves the usual ending, and then
    /// the agent has no command to hand anything back with.
    fn closing(&self) -> Option<String>;

    /// The files that go with the task. They are asked for when the session of the agent
    /// opens, so again when it is continued, and one that its model does not take is left out.
    fn attachments(&self) -> Vec<Attachment> {
        Vec::new()
    }

    /// Take what a command of the agent handed back: `words` are those after the command's
    /// verb, and `call` is the whole of it, from the session of the agent.
    ///
    /// # Errors
    ///
    /// Everything that is wrong with it, for the agent to correct. Nothing was taken
    /// then.
    async fn hand_back(&self, words: &[String], call: &Invocation)
    -> Result<String, HandBackError>;

    /// The agent ended. Called for every ending, so again when it was continued.
    async fn ended(&self, outcome: AgentOutcome);
}

/// Why nothing was handed back.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct HandBackError {
    /// What is wrong, one line each.
    pub problems: Vec<String>,
    /// What to do about it.
    pub hint: String,
}

impl HandBackError {
    #[must_use]
    pub fn new(problems: Vec<String>, hint: impl Into<String>) -> Self {
        Self {
            problems,
            hint: hint.into(),
        }
    }
}

/// The [`Assigner`] of one agent.
///
/// Two are equal when they are the same one.
#[derive(Clone)]
pub struct Assignment(Arc<dyn Assigner>);

impl Assignment {
    #[must_use]
    pub fn new(assigner: Arc<dyn Assigner>) -> Self {
        Self(assigner)
    }
}

impl Deref for Assignment {
    type Target = dyn Assigner;

    fn deref(&self) -> &Self::Target {
        self.0.as_ref()
    }
}

impl fmt::Debug for Assignment {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Assignment")
    }
}

impl PartialEq for Assignment {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for Assignment {}
