//! A reminder to save, beside a message of the owner in a session that has gone on a while.
//!
//! What is worth a note is often said in passing, and the model is busy with the work then.
//! It is counted in requests to the model, which follow how much was done.

use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_plugin_sdk::{
    FaultPolicy, ModelRequestAnswer, ModelRequestHook, ModelRequestInput, Result, SessionCtx,
    SessionOps, UserMessageAnswer, UserMessageHook, UserMessageInput, UserMessagePatch, WorkOrigin,
};

use crate::Memory;
use crate::command::is_unsaved;

/// How many requests go by before one, since the start, a save, or the last one.
pub(crate) const EVERY: usize = 8;
/// The most of them in a session.
pub(crate) const MOST: usize = 2;

pub(crate) const TEXT: &str = "Look back at this session: has the user said something that \
will still hold next time, or have you found out something that a later session would need, \
which is not saved yet? If so, save it with `memory save` in this turn. If not, go on, and \
say nothing about this.";

pub(crate) struct Reminds(pub(crate) Arc<Memory>);

/// Whether the owner works in this session, and the model can save something in it.
fn is_owners(session: &dyn SessionOps) -> bool {
    matches!(session.work_origin(), None | Some(WorkOrigin::Owner)) && !is_unsaved(session)
}

#[async_trait]
impl ModelRequestHook for Reminds {
    fn fault_policy(&self) -> FaultPolicy {
        FaultPolicy::FailOpen
    }

    async fn call(&self, _: ModelRequestInput, ctx: &SessionCtx) -> Result<ModelRequestAnswer> {
        if let Some(session) = ctx.session().filter(|session| is_owners(session.as_ref())) {
            self.0.sessions.asked(session.as_ref());
        }
        Ok(ModelRequestAnswer::unchanged())
    }
}

#[async_trait]
impl UserMessageHook for Reminds {
    fn fault_policy(&self) -> FaultPolicy {
        FaultPolicy::FailOpen
    }

    async fn call(&self, input: UserMessageInput, ctx: &SessionCtx) -> Result<UserMessageAnswer> {
        let due = ctx.session().filter(|session| {
            input.from.is_none()
                && is_owners(session.as_ref())
                && self.0.sessions.reminds(session.as_ref())
        });
        let Some(session) = due else {
            return Ok(UserMessageAnswer::unchanged());
        };
        let memory = Arc::clone(&self.0);
        let patch = UserMessagePatch::new(input.input)
            .with_note(Some(TEXT.to_owned()))
            .when_told(move || memory.sessions.reminded(session.as_ref()));
        Ok(UserMessageAnswer::Continue { patch: Some(patch) })
    }
}
