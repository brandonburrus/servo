//! What the plugin hears of a session.

use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_plugin_sdk::{
    FaultPolicy, ModelRequestAnswer, ModelRequestHook, ModelRequestInput, RegisteredHook, Registry,
    Result, SessionCtx, SessionEndAnswer, SessionEndHook, SessionEndInput, ToolAfterAnswer,
    ToolAfterHook, ToolAfterInput, TurnEndAnswer, TurnEndHook, TurnEndInput, TurnStartAnswer,
    TurnStartHook, TurnStartInput, UserMessageAnswer, UserMessageHook, UserMessageInput,
    UserMessagePatch,
};

use crate::track::{Hub, Told};

pub(crate) fn register(registry: &mut Registry, hub: &Arc<Hub>) {
    let own = Arc::new(Own(Arc::clone(hub)));
    registry.hook_turn_start(own.clone());
    registry.register(RegisteredHook::turn_end(crate::ID, own.clone()));
    registry.hook_user_message(own.clone());
    registry.hook_model_request(own.clone());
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
        let track = self.0.track(ctx);
        track.see_if_taken().await;
        track.agree().await;
        track.turn_started(&input.turn);
        Ok(TurnStartAnswer::Continue)
    }
}

#[async_trait]
impl TurnEndHook for Own {
    async fn call(&self, input: TurnEndInput, ctx: &SessionCtx) -> Result<TurnEndAnswer> {
        let track = self.0.track(ctx);
        track.turn_ended(&input.turn, input.reason);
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
        let track = self.0.track(ctx);
        track.see_if_taken().await;
        track.agree().await;
        let Some(told) = track.heard() else {
            return Ok(UserMessageAnswer::unchanged());
        };
        let patch = UserMessagePatch::new(input.input);
        let patch = match told {
            Told::Reminder(says) => patch.with_reminder(Some(says)),
            Told::News(says) => patch
                .with_note(Some(says.clone()))
                .when_told(move || track.was_told(&says)),
        };
        Ok(UserMessageAnswer::Continue { patch: Some(patch) })
    }
}

#[async_trait]
impl ModelRequestHook for Own {
    fn fault_policy(&self) -> FaultPolicy {
        FaultPolicy::FailOpen
    }

    async fn call(&self, input: ModelRequestInput, ctx: &SessionCtx) -> Result<ModelRequestAnswer> {
        let track = self.0.track(ctx);
        track.requested(input.request.messages.len()).await;
        Ok(ModelRequestAnswer::unchanged())
    }
}

#[async_trait]
impl ToolAfterHook for Own {
    async fn call(&self, _input: ToolAfterInput, ctx: &SessionCtx) -> Result<ToolAfterAnswer> {
        self.0.track(ctx).ran();
        Ok(ToolAfterAnswer::Continue { patch: None })
    }
}

#[async_trait]
impl SessionEndHook for Own {
    async fn call(&self, _input: SessionEndInput, ctx: &SessionCtx) -> Result<SessionEndAnswer> {
        // A reload leaves the plan as it is.
        if ctx.session_ending() {
            self.0.forget(ctx.session_id());
        }
        Ok(SessionEndAnswer::Continue)
    }
}
