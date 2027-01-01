//! Which model a stored session is on, and how much of its context is in use.

use servo_agent_plugin_sdk::{EventPayload, ReasoningEffort};

use super::{EVENTS_FILE, SessionId, SessionStore, StoreError, each_outline, parse_event};
use crate::session::{chosen_effort, standing_usage};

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
    /// The model of the session `id`, read without its lock.
    pub fn model_in_use(&self, id: &SessionId) -> Result<ModelInUse, StoreError> {
        let path = self.dir(id)?.join(EVENTS_FILE);
        let mut events = Vec::new();
        let mut edits = 0;
        // Most of a log is what was said and what commands printed, which says nothing of this.
        each_outline(&path, |outline, line, _| {
            if !SAYS.contains(&&*outline.kind) {
                return Ok(());
            }
            let Some(event) = parse_event(line) else {
                let reason = format!("a {} record does not read", outline.kind);
                return Err(StoreError::Corrupt {
                    path: path.clone(),
                    reason,
                });
            };
            edits += usize::from(matches!(event.payload, EventPayload::ContextEdit { .. }));
            events.push(event);
            Ok(())
        })?;
        let mut now = ModelInUse::default();
        for event in &events {
            match &event.payload {
                EventPayload::SessionCreated {
                    provider, model, ..
                } => {
                    now.provider.clone_from(provider);
                    now.model.clone_from(model);
                }
                EventPayload::SessionResumed {
                    provider, model, ..
                } => {
                    if let Some(provider) = provider {
                        now.provider.clone_from(provider);
                    }
                    if let Some(model) = model {
                        now.model.clone_from(model);
                    }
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
                _ => {}
            }
        }
        now.effort = chosen_effort(&events, &now.provider, &now.model);
        now.used = standing_usage(&events)
            .filter(|(_, carried)| edits <= *carried)
            .map(|(usage, _)| usage.input_tokens);
        Ok(now)
    }
}

/// The records that tell the model, its level, or how much of its context is in use.
const SAYS: [&str; 9] = [
    "session.created",
    "session.resumed",
    "session.reloaded",
    "model.changed",
    "reasoning.changed",
    "model.request",
    "model.response",
    "context.edit",
    "turn.finished",
];

#[cfg(test)]
mod tests;
