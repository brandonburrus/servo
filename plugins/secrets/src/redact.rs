//! Secret redaction hook for the secrets plugin.

#[cfg(test)]
pub(crate) use servo_agent_plugin_sdk::redaction::MARKER;
pub(crate) use servo_agent_plugin_sdk::redaction::PatternRedactor;
use servo_agent_plugin_sdk::redaction::Scrub;

use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_plugin_sdk::{
    FaultPolicy, HookPhase, ModelRequestAnswer, ModelRequestHook, ModelRequestInput,
    ModelRequestPatch, Redactor, Result, SecretStore, SessionCtx, SessionStartAnswer,
    SessionStartHook, SessionStartInput, ToolAfterAnswer, ToolAfterHook, ToolAfterInput,
    ToolAfterPatch, UserMessageAnswer, UserMessageHook, UserMessageInput, UserMessagePatch,
};

use crate::store::KeychainStore;

/// One hook point that scrubs secrets from what the model is about to see.
pub(crate) struct RedactionHook {
    store: Arc<KeychainStore>,
    redactor: PatternRedactor,
}

impl RedactionHook {
    pub(crate) fn new(store: Arc<KeychainStore>) -> Self {
        Self {
            store,
            redactor: PatternRedactor::new(),
        }
    }
}

#[async_trait]
impl SessionStartHook for RedactionHook {
    fn phase(&self) -> HookPhase {
        HookPhase::Early
    }

    fn fault_policy(&self) -> FaultPolicy {
        FaultPolicy::FailClosed
    }

    async fn call(
        &self,
        _input: SessionStartInput,
        _ctx: &SessionCtx,
    ) -> Result<SessionStartAnswer> {
        Ok(SessionStartAnswer::Continue)
    }
}

#[async_trait]
impl UserMessageHook for RedactionHook {
    fn phase(&self) -> HookPhase {
        HookPhase::Early
    }

    // A redaction fault must never turn this hook off: at points that can end the
    // action it stops or denies, and at the others it stays active so the next
    // message, request, or output is still scrubbed.
    fn fault_policy(&self) -> FaultPolicy {
        FaultPolicy::FailClosed
    }

    async fn call(&self, input: UserMessageInput, _ctx: &SessionCtx) -> Result<UserMessageAnswer> {
        let known = self.store.known_values();
        let redaction = self.redactor.redact(&input.input, &known);
        Ok(if redaction.count > 0 {
            UserMessageAnswer::Continue {
                patch: Some(UserMessagePatch::new(redaction.text)),
            }
        } else {
            UserMessageAnswer::unchanged()
        })
    }
}

#[async_trait]
impl ModelRequestHook for RedactionHook {
    fn phase(&self) -> HookPhase {
        HookPhase::Early
    }

    fn fault_policy(&self) -> FaultPolicy {
        FaultPolicy::FailClosed
    }

    async fn call(
        &self,
        input: ModelRequestInput,
        _ctx: &SessionCtx,
    ) -> Result<ModelRequestAnswer> {
        let known = self.store.known_values();
        let mut request = input.request;
        let changed = Scrub::new(&self.redactor, &known).request(&mut request);
        Ok(match changed {
            true => ModelRequestAnswer::Continue {
                patch: Some(ModelRequestPatch::new(request)),
            },
            false => ModelRequestAnswer::unchanged(),
        })
    }
}

#[async_trait]
impl ToolAfterHook for RedactionHook {
    fn phase(&self) -> HookPhase {
        HookPhase::Early
    }

    fn fault_policy(&self) -> FaultPolicy {
        FaultPolicy::FailClosed
    }

    async fn call(&self, input: ToolAfterInput, _ctx: &SessionCtx) -> Result<ToolAfterAnswer> {
        let known = self.store.known_values();
        let redaction = self.redactor.redact(&input.output.text, &known);
        Ok(if redaction.count > 0 {
            ToolAfterAnswer::Continue {
                patch: Some(ToolAfterPatch::new(redaction.text)),
            }
        } else {
            ToolAfterAnswer::unchanged()
        })
    }
}

#[cfg(test)]
mod tests;
