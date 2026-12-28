//! Which model a stored session is on, and how much of its context is in use.

use servo_agent_sdk::{EventPayload, ReasoningEffort};

use super::{SessionId, SessionStore, StoreError};
use crate::session::standing_usage;

/// What a resume of a stored session goes on with, as its log has it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ModelInUse {
    pub provider: String,
    /// The one that the owner chose, also while a backup answered last.
    pub model: String,
    /// Nothing for the model's own default.
    pub effort: Option<ReasoningEffort>,
    /// The input tokens of the last request. Nothing before the first reply, and none that a
    /// later change of the context or the model made wrong.
    pub used: Option<u64>,
}

impl SessionStore {
    /// The model of the session `id`, read as [`SessionStore::committed`] reads its log.
    pub fn model_in_use(&self, id: &SessionId) -> Result<ModelInUse, StoreError> {
        let events = self.committed(id)?;
        let mut now = ModelInUse::default();
        for event in &events {
            match &event.payload {
                EventPayload::SessionCreated {
                    provider,
                    model,
                    reasoning_effort,
                    ..
                } => {
                    now.provider.clone_from(provider);
                    now.model.clone_from(model);
                    now.effort.clone_from(reasoning_effort);
                }
                EventPayload::SessionResumed {
                    provider,
                    model,
                    reasoning_effort,
                    ..
                } => {
                    if let Some(provider) = provider {
                        now.provider.clone_from(provider);
                    }
                    if let Some(model) = model {
                        now.model.clone_from(model);
                    }
                    now.effort.clone_from(reasoning_effort);
                }
                EventPayload::ModelChanged {
                    provider,
                    model,
                    reason,
                    ..
                } if reason.is_owner() => {
                    now.provider.clone_from(provider);
                    now.model.clone_from(model);
                }
                EventPayload::ReasoningChanged { reasoning_effort } => {
                    now.effort.clone_from(reasoning_effort);
                }
                _ => {}
            }
        }
        let edits = events
            .iter()
            .filter(|event| matches!(event.payload, EventPayload::ContextEdit { .. }))
            .count();
        now.used = standing_usage(&events)
            .filter(|(_, carried)| edits <= *carried)
            .map(|(usage, _)| usage.input_tokens);
        Ok(now)
    }
}

#[cfg(test)]
mod tests;
