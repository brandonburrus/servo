//! What the plugin hears of a session: which branches it works on, and when a turn is over.

use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_plugin_sdk::{
    FaultPolicy, RegisteredHook, Registry, Result, SessionCtx, SessionEndAnswer, SessionEndHook,
    SessionEndInput, ToolAfterAnswer, ToolAfterHook, ToolAfterInput, ToolAfterPatch, TurnEndAnswer,
    TurnEndHook, TurnEndInput, TurnStartAnswer, TurnStartHook, TurnStartInput, UserMessageAnswer,
    UserMessageHook, UserMessageInput, UserMessagePatch,
};

use crate::track::{Around, Hub};

pub(crate) fn register(registry: &mut Registry, hub: &Arc<Hub>, around: &Around) {
    let own = Arc::new(Own {
        hub: Arc::clone(hub),
        around: around.clone(),
    });
    registry.hook_turn_start(own.clone());
    registry.register(RegisteredHook::turn_end(crate::ID, own.clone()));
    registry.hook_tool_after(own.clone());
    registry.hook_user_message(own.clone());
    registry.hook_session_end(own);
    let below = Arc::new(Below(Arc::clone(hub)));
    registry.in_children(|registry| {
        registry.hook_tool_after(below.clone());
        registry.register(RegisteredHook::turn_end(crate::ID, below));
    });
}

/// The hooks of a session that a person started.
struct Own {
    hub: Arc<Hub>,
    around: Around,
}

#[async_trait]
impl TurnStartHook for Own {
    fn fault_policy(&self) -> FaultPolicy {
        FaultPolicy::FailOpen
    }

    async fn call(&self, input: TurnStartInput, ctx: &SessionCtx) -> Result<TurnStartAnswer> {
        let track = self.hub.track(ctx, &self.around);
        track.on_branch(ctx.cwd());
        let mut state = track.state();
        state.turn = Some(input.turn);
        state.owners = std::mem::take(&mut state.wrote);
        drop(state);
        Ok(TurnStartAnswer::Continue)
    }
}

#[async_trait]
impl TurnEndHook for Own {
    async fn call(&self, input: TurnEndInput, ctx: &SessionCtx) -> Result<TurnEndAnswer> {
        let track = self.hub.track(ctx, &self.around);
        track.on_branch(ctx.cwd());
        track.turn_ended(&input.turn, input.reason);
        Ok(TurnEndAnswer::Continue)
    }
}

#[async_trait]
impl ToolAfterHook for Own {
    async fn call(&self, input: ToolAfterInput, ctx: &SessionCtx) -> Result<ToolAfterAnswer> {
        let track = self.hub.track(ctx, &self.around);
        track.on_branch(ctx.cwd());
        track.printed(&input.output.text);
        track.say_posted();
        let patch = track.mention().map(|says| {
            let text = input.output.text.trim_end_matches('\n');
            let gap = if text.is_empty() { "" } else { "\n\n" };
            ToolAfterPatch::new(format!("{text}{gap}{says}\n"))
        });
        Ok(ToolAfterAnswer::Continue { patch })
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
        let track = self.hub.track(ctx, &self.around);
        track.wrote();
        let Some((text, facts)) = track.tell() else {
            return Ok(UserMessageAnswer::unchanged());
        };
        let patch = UserMessagePatch::new(input.input)
            .with_note(Some(text))
            .when_told(move || track.told(&facts));
        Ok(UserMessageAnswer::Continue { patch: Some(patch) })
    }
}

#[async_trait]
impl SessionEndHook for Own {
    async fn call(&self, _input: SessionEndInput, ctx: &SessionCtx) -> Result<SessionEndAnswer> {
        if self
            .hub
            .known()
            .is_some_and(|track| track.id == *ctx.session_id())
        {
            self.hub.forget();
        }
        Ok(SessionEndAnswer::Continue)
    }
}

/// The hooks of its agents, whose branches are the session's too.
struct Below(Arc<Hub>);

impl Below {
    fn on_branch(&self, ctx: &SessionCtx) {
        if let Some(track) = self.0.known() {
            track.on_branch(ctx.cwd());
        }
    }
}

#[async_trait]
impl ToolAfterHook for Below {
    async fn call(&self, input: ToolAfterInput, ctx: &SessionCtx) -> Result<ToolAfterAnswer> {
        self.on_branch(ctx);
        if let Some(track) = self.0.known() {
            track.printed(&input.output.text);
        }
        Ok(ToolAfterAnswer::Continue { patch: None })
    }
}

#[async_trait]
impl TurnEndHook for Below {
    async fn call(&self, _input: TurnEndInput, ctx: &SessionCtx) -> Result<TurnEndAnswer> {
        self.on_branch(ctx);
        if let Some(track) = self.0.known() {
            track.agent_ended();
        }
        Ok(TurnEndAnswer::Continue)
    }
}

#[cfg(test)]
mod tests;
