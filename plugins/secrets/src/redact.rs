//! Secret redaction hook for the secrets plugin.

#[cfg(test)]
pub(crate) use servo_agent_sdk::redaction::MARKER;
pub(crate) use servo_agent_sdk::redaction::PatternRedactor;

use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_sdk::{
    ContentPart, FaultPolicy, Hook, HookEvent, HookOutcome, HookPoint, Message, Redactor, Result,
    SecretStore, SessionCtx,
};

use crate::store::KeychainStore;

/// One hook point that scrubs secrets from what the model is about to see.
pub(crate) struct RedactionHook {
    store: Arc<KeychainStore>,
    point: HookPoint,
    redactor: PatternRedactor,
}

impl RedactionHook {
    pub(crate) fn new(store: Arc<KeychainStore>, point: HookPoint) -> Self {
        Self {
            store,
            point,
            redactor: PatternRedactor::new(),
        }
    }
}

#[async_trait]
impl Hook for RedactionHook {
    fn point(&self) -> HookPoint {
        self.point
    }

    fn priority(&self) -> i32 {
        100
    }

    // A redaction fault must never turn this hook off: at points that can end the
    // action it stops or denies, and at the others it stays active so the next
    // message, request, or output is still scrubbed.
    fn fault_policy(&self) -> FaultPolicy {
        FaultPolicy::FailClosed
    }

    async fn call(&self, event: &mut HookEvent<'_>, _ctx: &SessionCtx) -> Result<HookOutcome> {
        if matches!(event, HookEvent::SessionStart { .. }) {
            return Ok(HookOutcome::Continue);
        }
        let redactor = &self.redactor;
        let known = self.store.known_values();
        match event {
            HookEvent::ToolAfter { output } => {
                let redaction = redactor.redact(&output.text, &known);
                if redaction.count > 0 {
                    output.set_text(redaction.text);
                }
            }
            HookEvent::UserMessage { input } => {
                let redaction = redactor.redact(input, &known);
                if redaction.count > 0 {
                    **input = redaction.text;
                }
            }
            HookEvent::ModelRequest { request } => {
                for message in &mut request.messages {
                    match message {
                        Message::User { content } => {
                            for part in content {
                                if let ContentPart::Text { text } = part {
                                    let redaction = redactor.redact(text, &known);
                                    if redaction.count > 0 {
                                        *text = redaction.text;
                                    }
                                }
                            }
                        }
                        Message::Developer { content } => {
                            let redaction = redactor.redact(content, &known);
                            if redaction.count > 0 {
                                *content = redaction.text;
                            }
                        }
                        Message::Assistant {
                            content,
                            reasoning,
                            tool_calls,
                        } => {
                            let redaction = redactor.redact(content, &known);
                            if redaction.count > 0 {
                                *content = redaction.text;
                            }
                            if let Some(reasoning) = reasoning {
                                let redaction = redactor.redact(reasoning, &known);
                                if redaction.count > 0 {
                                    *reasoning = redaction.text;
                                }
                            }
                            for call in tool_calls {
                                if let Some(redacted) =
                                    redactor.redact_tool_call_arguments(&call.arguments_raw, &known)
                                {
                                    call.arguments_raw = redacted;
                                }
                            }
                        }
                        Message::Tool { content, .. } => {
                            let redaction = redactor.redact(content, &known);
                            if redaction.count > 0 {
                                *content = redaction.text;
                            }
                        }
                        _ => {}
                    }
                }
                let redaction = redactor.redact(&request.system_prompt, &known);
                if redaction.count > 0 {
                    request.system_prompt = redaction.text;
                }
            }
            _ => {}
        }
        Ok(HookOutcome::Continue)
    }
}

#[cfg(test)]
mod tests;
