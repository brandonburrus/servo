//! Compacting on its own: remember each reply's size, and at the start of a turn
//! compact when the last request came within the threshold of the window.

use std::time::Duration;

use async_trait::async_trait;
use servo_agent_sdk::{
    ContextInfo, FaultPolicy, Hook, HookEvent, HookOutcome, HookPoint, ModelRef, Result,
    SessionCtx, SessionHandle,
};

use crate::compact::{Outcome, compact};

/// The automatic compaction hook asks the host for a bounded timeout, leaving time
/// to report the failure before the hook chain's own timeout disables the hook.
const ATTEMPT_TIMEOUT: Duration = Duration::from_secs(90);

/// At most this many turn starts are skipped between failed attempts.
const MAX_BACKOFF_TURNS: u32 = 15;

/// What the plugin keeps for a session.
#[derive(Debug, Default)]
struct Reading {
    /// The input tokens the last reply reported for its request.
    input_tokens: Option<u64>,
    /// Whether the person was already told the model's window is unknown.
    warned_unknown_window: bool,
    /// The summarizer attempt that failed and the context it failed on.
    failure: Option<Failure>,
}

/// A failed automatic compaction, kept until it succeeds or its inputs change.
#[derive(Debug)]
struct Failure {
    /// How many consecutive attempts have failed.
    attempts: u32,
    /// How many turn starts to skip before trying again.
    skip_turns: u32,
    /// The session model when the attempts began.
    model: Option<ModelRef>,
    /// The model's context window when the attempts began.
    window: Option<u64>,
    /// The context edits and older region as they were at the last attempt.
    mark: Option<ContextMark>,
}

/// The part of the context a compaction may replace, as a cheap change marker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ContextMark {
    edits: usize,
    older_entries: usize,
}

fn context_mark(info: &ContextInfo) -> ContextMark {
    let older_entries = info
        .entries
        .iter()
        .rposition(|entry| entry.role == "user" && !entry.steered)
        .unwrap_or(0);
    ContextMark {
        edits: info.edits.len(),
        older_entries,
    }
}

async fn read_context_mark(session: &dyn SessionHandle) -> Option<ContextMark> {
    session.context().await.ok().as_ref().map(context_mark)
}

fn retry_skip(attempts: u32) -> u32 {
    let exponent = attempts.saturating_sub(1).min(4);
    (1u32 << exponent).min(MAX_BACKOFF_TURNS)
}

/// Remembers the input tokens each reply reports.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct RecordUsage;

#[async_trait]
impl Hook for RecordUsage {
    fn point(&self) -> HookPoint {
        HookPoint::ModelResponse
    }

    async fn call(&self, event: &mut HookEvent<'_>, ctx: &SessionCtx) -> Result<HookOutcome> {
        if let HookEvent::ModelResponse { reply } = event {
            // A provider that reports no usage says zero, which is not a size.
            if reply.usage.input_tokens > 0 {
                ctx.with_state(|reading: &mut Reading| {
                    reading.input_tokens = Some(reply.usage.input_tokens);
                });
            }
        }
        Ok(HookOutcome::Continue)
    }
}

/// Compacts at the start of a turn once the context nears the window.
///
/// It never stops the turn: whatever goes wrong, the turn runs on the context it
/// had, and the person is told.
#[derive(Clone, Copy, Debug)]
pub(crate) struct AutoCompact {
    /// The percentage of the window at which to compact.
    pub threshold_percent: u8,
}

#[async_trait]
impl Hook for AutoCompact {
    fn point(&self) -> HookPoint {
        HookPoint::TurnStart
    }

    fn fault_policy(&self) -> FaultPolicy {
        FaultPolicy::FailOpen
    }

    async fn call(&self, _event: &mut HookEvent<'_>, ctx: &SessionCtx) -> Result<HookOutcome> {
        // Nothing has been measured yet: the first turn of a session, or the first
        // after a resume, has no reply to read a size from.
        let Some(used) = ctx.with_state(|reading: &mut Reading| reading.input_tokens) else {
            return Ok(HookOutcome::Continue);
        };
        let Some(window) = ctx.context_window() else {
            let first = ctx.with_state(|reading: &mut Reading| {
                !std::mem::replace(&mut reading.warned_unknown_window, true)
            });
            if first {
                ctx.warn(
                    "automatic compaction is on but this model's context window is unknown, so \
                     it cannot tell when to compact; set \
                     providers.<name>.models.<id>.context_window",
                );
            }
            return Ok(HookOutcome::Continue);
        };
        if u128::from(used) * 100 < u128::from(window) * u128::from(self.threshold_percent) {
            // The context came back below the threshold, so the next crossing is
            // a fresh attempt cycle rather than a continuation of a failure.
            ctx.with_state(|reading: &mut Reading| reading.failure = None);
            return Ok(HookOutcome::Continue);
        }
        let Some(session) = ctx.session() else {
            return Ok(HookOutcome::Continue);
        };
        let model = ctx.model();
        let mark = read_context_mark(&*session).await;
        let retry = ctx.with_state(|reading: &mut Reading| {
            let Some(failure) = reading.failure.as_mut() else {
                return true;
            };
            let inputs_changed = failure.model != model
                || failure.window != Some(window)
                || failure.mark.is_some_and(|before| {
                    mark.is_some_and(|now| {
                        now.edits != before.edits || now.older_entries < before.older_entries
                    })
                });
            if inputs_changed {
                reading.failure = None;
                return true;
            }
            if failure.skip_turns > 0 {
                failure.skip_turns -= 1;
                return false;
            }
            true
        });
        if !retry {
            return Ok(HookOutcome::Continue);
        }
        let attempt = match tokio::time::timeout(ATTEMPT_TIMEOUT, compact(&*session)).await {
            Ok(result) => result,
            Err(_) => Err(format!(
                "the summarizer did not finish within {} seconds",
                ATTEMPT_TIMEOUT.as_secs()
            )),
        };
        match attempt {
            Ok(Outcome::Nothing) => {
                ctx.with_state(|reading: &mut Reading| reading.failure = None);
            }
            Ok(compacted) => {
                // The count described the context before it was replaced; the next
                // reply measures the new one.
                ctx.with_state(|reading: &mut Reading| {
                    reading.input_tokens = None;
                    reading.failure = None;
                });
                ctx.warn(&compacted.describe());
            }
            Err(reason) => {
                let skip = ctx.with_state(|reading: &mut Reading| {
                    let attempts = reading
                        .failure
                        .as_ref()
                        .map_or(1, |failure| failure.attempts.saturating_add(1));
                    let skip = retry_skip(attempts);
                    reading.failure = Some(Failure {
                        attempts,
                        skip_turns: skip,
                        model: model.clone(),
                        window: Some(window),
                        mark,
                    });
                    skip
                });
                ctx.warn(&format!(
                    "automatic compaction failed and changed nothing: {reason}; skipping {skip} turn start(s) before trying again"
                ));
            }
        }
        Ok(HookOutcome::Continue)
    }
}

#[cfg(test)]
mod tests;
