//! What the plugin hears of a session, and the turns that it starts or stops there.

use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_plugin_sdk::{
    FaultPolicy, ModelRequestAnswer, ModelRequestHook, ModelRequestInput, ModelResponseAnswer,
    ModelResponseHook, ModelResponseInput, RegisteredHook, Registry, Result, SessionCtx,
    SessionEndAnswer, SessionEndHook, SessionEndInput, StopKind, ToolAfterAnswer, ToolAfterHook,
    ToolAfterInput, ToolBeforeAnswer, ToolBeforeHook, ToolBeforeInput, TurnEndAnswer, TurnEndHook,
    TurnEndInput, TurnStartAnswer, TurnStartHook, TurnStartInput, UserMessageAnswer,
    UserMessageHook, UserMessageInput, UserMessagePatch,
};

use crate::evidence::{ended, is_ours};
use crate::track::{Hub, Told};

pub(crate) fn register(registry: &mut Registry, hub: &Arc<Hub>) {
    let own = Arc::new(Own(Arc::clone(hub)));
    registry.hook_turn_start(own.clone());
    registry.register(RegisteredHook::turn_end(crate::ID, own.clone()));
    registry.hook_user_message(own.clone());
    registry.hook_model_request(own.clone());
    registry.hook_model_response(own.clone());
    registry.hook_tool_before(own.clone());
    registry.hook_tool_after(own.clone());
    registry.hook_session_end(own);
}

/// The hooks of a session that a person started.
struct Own(Arc<Hub>);

#[async_trait]
impl TurnStartHook for Own {
    fn fault_policy(&self) -> FaultPolicy {
        FaultPolicy::FailOpen
    }

    async fn call(&self, input: TurnStartInput, ctx: &SessionCtx) -> Result<TurnStartAnswer> {
        Ok(match self.0.track(ctx).turn_started(&input.turn) {
            true => TurnStartAnswer::Continue,
            false => TurnStartAnswer::stop("the goal is not worked on any more"),
        })
    }
}

#[async_trait]
impl TurnEndHook for Own {
    async fn call(&self, input: TurnEndInput, ctx: &SessionCtx) -> Result<TurnEndAnswer> {
        self.0
            .track(ctx)
            .turn_ended(&input.turn, input.reason)
            .await;
        Ok(TurnEndAnswer::Continue)
    }
}

#[async_trait]
impl UserMessageHook for Own {
    fn fault_policy(&self) -> FaultPolicy {
        FaultPolicy::FailOpen
    }

    async fn call(&self, input: UserMessageInput, ctx: &SessionCtx) -> Result<UserMessageAnswer> {
        if input.from.is_some() {
            return Ok(UserMessageAnswer::unchanged());
        }
        let Some(told) = self
            .0
            .track(ctx)
            .heard(&input.input, input.typed.as_deref())
            .await
        else {
            return Ok(UserMessageAnswer::unchanged());
        };
        let patch = UserMessagePatch::new(input.input);
        Ok(UserMessageAnswer::Continue {
            patch: Some(match told {
                Told::Brief(brief) => patch.with_note(Some(brief)),
                Told::Reminder(reminder) => patch.with_reminder(Some(reminder)),
            }),
        })
    }
}

#[async_trait]
impl ModelRequestHook for Own {
    fn fault_policy(&self) -> FaultPolicy {
        FaultPolicy::FailOpen
    }

    async fn call(
        &self,
        _input: ModelRequestInput,
        ctx: &SessionCtx,
    ) -> Result<ModelRequestAnswer> {
        let track = self.0.track(ctx);
        // The owner's message is in the conversation by now.
        track.say_what_waits();
        Ok(match track.may_ask() {
            Ok(()) => ModelRequestAnswer::unchanged(),
            Err(why) => ModelRequestAnswer::stop_for(
                StopKind::new(StopKind::LIMIT),
                why,
                "say below whether the goal goes on",
            ),
        })
    }
}

#[async_trait]
impl ModelResponseHook for Own {
    async fn call(
        &self,
        input: ModelResponseInput,
        ctx: &SessionCtx,
    ) -> Result<ModelResponseAnswer> {
        self.0.track(ctx).said(&input.reply.text());
        Ok(ModelResponseAnswer::Continue)
    }
}

#[async_trait]
impl ToolBeforeHook for Own {
    fn fault_policy(&self) -> FaultPolicy {
        // It only looks.
        FaultPolicy::FailOpen
    }

    async fn call(&self, input: ToolBeforeInput, ctx: &SessionCtx) -> Result<ToolBeforeAnswer> {
        let args = &input.call.args;
        if !is_ours(&args.command) {
            let what = (args.description.clone(), args.command.clone());
            let track = self.0.track(ctx);
            track
                .state()
                .calls
                .insert(input.call.call_id.to_string(), what);
        }
        Ok(ToolBeforeAnswer::unchanged())
    }
}

#[async_trait]
impl ToolAfterHook for Own {
    async fn call(&self, input: ToolAfterInput, ctx: &SessionCtx) -> Result<ToolAfterAnswer> {
        let track = self.0.track(ctx);
        let output = &input.output;
        let what = track.state().calls.remove(output.call_id.as_str());
        if let Some(what) = what {
            track.ran(what, ended(output), &output.text);
        }
        Ok(ToolAfterAnswer::Continue { patch: None })
    }
}

#[async_trait]
impl SessionEndHook for Own {
    async fn call(&self, _input: SessionEndInput, ctx: &SessionCtx) -> Result<SessionEndAnswer> {
        // A reload leaves the goal as it is.
        if ctx.session_ending() {
            self.0.forget(ctx.session_id());
        }
        Ok(SessionEndAnswer::Continue)
    }
}

#[cfg(test)]
mod tests;
