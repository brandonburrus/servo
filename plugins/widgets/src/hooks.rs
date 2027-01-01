//! What the plugin hears of a session: what widgets are told, and when the model gets its
//! command.

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Instant;

use async_trait::async_trait;
use serde_json::{Value, json};
use servo_agent_plugin_sdk::{
    FaultPolicy, ModelResponseAnswer, ModelResponseHook, ModelResponseInput, RegisteredHook,
    Registry, Result, SessionCtx, SessionEndAnswer, SessionEndHook, SessionEndInput,
    ToolAfterAnswer, ToolAfterHook, ToolAfterInput, ToolBeforeAnswer, ToolBeforeHook,
    ToolBeforeInput, TurnEndAnswer, TurnEndHook, TurnEndInput, TurnReason, TurnStartAnswer,
    TurnStartHook, TurnStartInput, UserMessageAnswer, UserMessageHook, UserMessageInput,
    UserMessagePatch,
};

use crate::ID;
use crate::folder;
use crate::hub::{Hub, lock, redacted};
use crate::words::{NOTE, NOTE_NEW};

/// Says in the session's own folder that the model has the command there.
const OFFERED: &str = "offered";
/// The longest message, or output of a command, that a widget is told.
const TEXT_MOST: usize = 64 * 1024;

pub(crate) fn register(registry: &mut Registry, hub: &Arc<Hub>) {
    let own = Arc::new(Own(Arc::clone(hub)));
    registry.hook_turn_start(own.clone());
    registry.register(RegisteredHook::turn_end(ID, own.clone()));
    registry.hook_user_message(own.clone());
    registry.hook_model_response(own.clone());
    registry.hook_tool_before(own.clone());
    registry.hook_tool_after(own.clone());
    registry.hook_session_end(own);
}

/// The hooks of a session that a person started.
struct Own(Arc<Hub>);

impl Own {
    fn clean(ctx: &SessionCtx, value: Value) -> Value {
        redacted(value, &|text| ctx.redact(text))
    }
}

fn offered(ctx: &SessionCtx) -> Option<PathBuf> {
    ctx.plugin_dir().map(|dir| dir.join(OFFERED))
}

/// Whether the model has the command in the session of `ctx`.
pub(crate) fn is_offered(ctx: &SessionCtx) -> bool {
    offered(ctx).is_some_and(|file| file.exists())
}

/// `text`, or its end when it is long.
fn end(text: &str) -> &str {
    &text[text.ceil_char_boundary(text.len().saturating_sub(TEXT_MOST))..]
}

#[async_trait]
impl TurnStartHook for Own {
    fn fault_policy(&self) -> FaultPolicy {
        FaultPolicy::FailOpen
    }

    async fn call(&self, _input: TurnStartInput, ctx: &SessionCtx) -> Result<TurnStartAnswer> {
        if is_offered(ctx) {
            // As it was before the session was closed.
            self.0.offered.store(true, Ordering::SeqCst);
        }
        let room = self.0.room(ctx.session_id());
        room.turn_runs.store(true, Ordering::SeqCst);
        *lock(&room.turn_began) = Some(Instant::now());
        room.tell_known("turn.started", json!({}));
        Ok(TurnStartAnswer::Continue)
    }
}

#[async_trait]
impl TurnEndHook for Own {
    async fn call(&self, input: TurnEndInput, ctx: &SessionCtx) -> Result<TurnEndAnswer> {
        let room = self.0.room(ctx.session_id());
        room.no_longer("turn.started");
        let began = lock(&room.turn_began).take();
        let seconds = began.map_or(0, |began| began.elapsed().as_secs());
        let reason = match input.reason {
            TurnReason::Completed => "completed",
            TurnReason::Interrupted => "interrupted",
            TurnReason::Error => "error",
            _ => "stopped",
        };
        lock(&room.calls).clear();
        room.tell(
            "turn.ended",
            &json!({"reason": reason, "seconds": seconds}),
            None,
        );
        room.turn_ended();
        Ok(TurnEndAnswer::Continue)
    }
}

#[async_trait]
impl UserMessageHook for Own {
    fn fault_policy(&self) -> FaultPolicy {
        FaultPolicy::FailOpen
    }

    async fn call(&self, input: UserMessageInput, ctx: &SessionCtx) -> Result<UserMessageAnswer> {
        // Only what the owner typed counts. A task of an agent and text from elsewhere don't.
        let Some(typed) = input.typed.as_deref().filter(|_| input.from.is_none()) else {
            return Ok(UserMessageAnswer::unchanged());
        };
        let room = self.0.room(ctx.session_id());
        if room.wants("message") {
            let said = json!({"from": "user", "text": end(typed)});
            room.tell("message", &Self::clean(ctx, said), None);
        }
        let note = match room.wished.swap(false, Ordering::SeqCst) {
            true => NOTE_NEW,
            false if has_word(typed) && room.is_seen() => NOTE,
            false => return Ok(UserMessageAnswer::unchanged()),
        };
        if self.0.holds().await.is_err() {
            return Ok(UserMessageAnswer::unchanged());
        }
        if let Some(file) = offered(ctx) {
            let made = file.parent().map_or(Ok(()), folder::make);
            if made.and_then(|()| fs::write(file, "")).is_err() {
                return Ok(UserMessageAnswer::unchanged());
            }
        }
        self.0.offered.store(true, Ordering::SeqCst);
        Ok(UserMessageAnswer::Continue {
            patch: Some(UserMessagePatch::new(input.input).with_reminder(Some(note.to_owned()))),
        })
    }
}

/// Whether `widget` or `widgets` is in `text` as a word of its own, and not as a part of a
/// name, a path, or an address.
fn has_word(text: &str) -> bool {
    let lower = text.to_lowercase();
    lower.match_indices("widget").any(|(at, word)| {
        let before = lower[..at].chars().next_back();
        let after = &lower[at + word.len()..];
        let after = after.strip_prefix('s').unwrap_or(after);
        let mut rest = after.chars();
        let (next, second) = (rest.next(), rest.next());
        let joins =
            |c: char| c.is_alphanumeric() || matches!(c, '_' | '-' | '/' | '\\' | '@' | '.');
        let goes_on = match next {
            // The end of a sentence, or the name of a file.
            Some('.') => second.is_some_and(char::is_alphanumeric),
            Some(next) => joins(next),
            None => false,
        };
        !before.is_some_and(joins) && !goes_on
    })
}

#[async_trait]
impl ModelResponseHook for Own {
    async fn call(
        &self,
        input: ModelResponseInput,
        ctx: &SessionCtx,
    ) -> Result<ModelResponseAnswer> {
        let room = self.0.room(ctx.session_id());
        room.used_more();
        let text = input.reply.text();
        if !text.trim().is_empty() && room.wants("message") {
            let said = json!({"from": "model", "text": end(&text)});
            room.tell("message", &Self::clean(ctx, said), None);
        }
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
        let room = self.0.room(ctx.session_id());
        if room.wants("command.ended") {
            let (id, command) = (input.call.call_id.to_string(), input.call.args.command);
            lock(&room.calls).insert(id, command);
        }
        Ok(ToolBeforeAnswer::unchanged())
    }
}

#[async_trait]
impl ToolAfterHook for Own {
    async fn call(&self, input: ToolAfterInput, ctx: &SessionCtx) -> Result<ToolAfterAnswer> {
        let room = self.0.room(ctx.session_id());
        let output = &input.output;
        let command = lock(&room.calls).remove(output.call_id.as_str());
        if let Some(command) = command {
            let ended = json!({
                "name": program(&command),
                "exit_code": output.exit_code,
                "seconds": output.duration_ms / 1000,
            });
            let more = json!({"command": end(&command), "output": end(&output.text)});
            let more = Self::clean(ctx, more);
            room.tell("command.ended", &Self::clean(ctx, ended), Some(&more));
        }
        Ok(ToolAfterAnswer::Continue { patch: None })
    }
}

#[async_trait]
impl SessionEndHook for Own {
    async fn call(&self, _input: SessionEndInput, ctx: &SessionCtx) -> Result<SessionEndAnswer> {
        // A reload leaves what runs as it is.
        if ctx.session_ending() {
            self.0.forget(ctx.session_id());
        }
        Ok(SessionEndAnswer::Continue)
    }
}

/// The name of the program that `command` starts, without a word more: what follows it can be
/// anything.
fn program(command: &str) -> String {
    let mut rest = command.trim_start();
    // `cd` only says where the next one runs.
    while let Some((first, more)) = rest.split_once("&&") {
        match first.trim_start().starts_with("cd ") {
            true => rest = more.trim_start(),
            false => break,
        }
    }
    let is_name = |word: &&str| {
        let sets = word.split_once('=').is_some_and(|(name, _)| {
            !name.is_empty() && name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
        });
        !sets
    };
    let word = rest.split_whitespace().find(is_name).unwrap_or_default();
    let word = word.rsplit('/').next().unwrap_or_default();
    let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '+');
    match !word.is_empty() && word.len() <= 64 && word.chars().all(plain) {
        true => word.to_owned(),
        false => "sh".to_owned(),
    }
}

#[cfg(test)]
mod tests;
