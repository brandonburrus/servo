//! Secret redaction hook for the secrets plugin.

#[cfg(test)]
pub(crate) use servo_agent_sdk::redaction::MARKER;
pub(crate) use servo_agent_sdk::redaction::PatternRedactor;

use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_sdk::{
    ContentPart, FaultPolicy, HookPhase, Message, ModelRequestAnswer, ModelRequestHook,
    ModelRequestInput, Redactor, Result, SecretStore, SessionCtx, SessionStartAnswer,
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
        let redactor = &self.redactor;
        let mut request = input.request;
        for message in &mut request.messages {
            match message {
                Message::User { content, name } => {
                    if let Some(name) = name {
                        let redaction = redactor.redact(name, &known);
                        if redaction.count > 0 {
                            *name = redaction.text;
                        }
                    }
                    for part in content {
                        if let ContentPart::Text { text } = part {
                            let redaction = redactor.redact(text, &known);
                            if redaction.count > 0 {
                                *text = redaction.text;
                            }
                        }
                    }
                }
                Message::Outside { content, from } => {
                    let texts = content.iter_mut().filter_map(|part| match part {
                        ContentPart::Text { text } => Some(text),
                        _ => None,
                    });
                    for text in texts.chain([from]) {
                        let redaction = redactor.redact(text, &known);
                        if redaction.count > 0 {
                            *text = redaction.text;
                        }
                    }
                }
                Message::Developer { content } | Message::Report { content } => {
                    let redaction = redactor.redact(content, &known);
                    if redaction.count > 0 {
                        *content = redaction.text;
                    }
                }
                Message::Assistant { blocks, name, .. } => {
                    if let Some(name) = name {
                        let redaction = redactor.redact(name, &known);
                        if redaction.count > 0 {
                            *name = redaction.text;
                        }
                    }
                    for block in blocks {
                        match block {
                            servo_agent_sdk::AssistantBlock::Text(servo_agent_sdk::TextBlock {
                                text,
                                ..
                            })
                            | servo_agent_sdk::AssistantBlock::Reasoning(
                                servo_agent_sdk::ReasoningBlock { text, .. },
                            ) => {
                                let redaction = redactor.redact(text, &known);
                                if redaction.count > 0 {
                                    *text = redaction.text;
                                }
                            }
                            servo_agent_sdk::AssistantBlock::ToolCall(call) => {
                                if let Some(redacted) =
                                    redactor.redact_tool_call_arguments(&call.arguments_raw, &known)
                                {
                                    call.arguments_raw = redacted;
                                }
                            }
                            _ => {}
                        }
                    }
                }
                Message::Tool { content, .. } => {
                    for part in content {
                        if let ContentPart::Text { text } = part {
                            let redaction = redactor.redact(text, &known);
                            if redaction.count > 0 {
                                *text = redaction.text;
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        let redaction = redactor.redact(&request.system_prompt, &known);
        if redaction.count > 0 {
            request.system_prompt = redaction.text;
        }
        Ok(ModelRequestAnswer::Continue {
            patch: Some(servo_agent_sdk::ModelRequestPatch::new(request)),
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
