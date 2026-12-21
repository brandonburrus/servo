//! The meter: a one-line reading of how full the context is, appended to a tool
//! result when the context first reaches each 10% step from 50% up, so the model
//! hears about a filling window without being told on every call. From 90% the
//! reading is a warning that names the command to reach for.

use async_trait::async_trait;
use servo_agent_sdk::{Hook, HookEvent, HookOutcome, HookPoint, Result, SessionCtx};

/// The first percentage the meter speaks at, and the width of each step after it.
const FIRST_STEP: u64 = 50;
const STEP: u64 = 10;
/// From here the percentage becomes a warning that says what to do about it.
const WARN_AT: u64 = 90;

/// What the plugin keeps for a session.
#[derive(Debug, Default)]
struct Reading {
    /// How full the window was at the last reply that reported usage, in whole
    /// percent. `None` until a reply has reported usage against a known window.
    percent: Option<u64>,
    /// The highest step the model has been told about since the context last
    /// fell below it.
    announced: Option<u64>,
}

/// The step a percentage sits in: 50 for 50 to 59, 60 for 60 to 69, and so on.
/// Below the first step there is none.
fn step_of(percent: u64) -> Option<u64> {
    (percent >= FIRST_STEP).then(|| percent / STEP * STEP)
}

/// The line for a window `percent` full.
fn line(percent: u64) -> String {
    if percent >= WARN_AT {
        format!(
            "[context is at {percent}%, use the `context` command to drop or summarize old \
             messages; try `context --help`]"
        )
    } else {
        format!("[context {percent}%]")
    }
}

/// Remembers how full each reply left the window.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct RecordUsage;

#[async_trait]
impl Hook for RecordUsage {
    fn point(&self) -> HookPoint {
        HookPoint::ModelResponse
    }

    async fn call(&self, event: &mut HookEvent<'_>, ctx: &SessionCtx) -> Result<HookOutcome> {
        if let HookEvent::ModelResponse { reply } = event {
            // A provider that reports no usage says zero, which is not a context
            // of zero tokens: keep what the last honest reply said instead.
            let used = reply.usage.input_tokens;
            // No window, no percentage: `context usage` says the window is unset. What
            // was worked out against a window the session no longer has is dropped
            // with it, and so is what the model was told about it, so a window that
            // comes back is announced afresh.
            let Some(window) = ctx.context_window().filter(|window| *window > 0) else {
                ctx.with_state(|reading: &mut Reading| *reading = Reading::default());
                return Ok(HookOutcome::Continue);
            };
            if used > 0 {
                let percent = used.saturating_mul(100) / window;
                ctx.with_state(|reading: &mut Reading| {
                    reading.percent = Some(percent);
                    // A fall re-arms the meter: dropping below a step it already
                    // announced means the next climb past it is news again.
                    let step = step_of(percent);
                    if step < reading.announced {
                        reading.announced = step;
                    }
                });
            }
        }
        Ok(HookOutcome::Continue)
    }
}

/// Appends `[context N%]` to a tool result when the window first reaches a new
/// step of 10% from 50% up, and a warning in its place from 90%.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct MeterLine;

#[async_trait]
impl Hook for MeterLine {
    fn point(&self) -> HookPoint {
        HookPoint::ToolAfter
    }

    /// Last in the chain, so what a redactor or another rewrite left is what is
    /// measured against and the line is the final thing the model reads.
    fn priority(&self) -> i32 {
        1000
    }

    async fn call(&self, event: &mut HookEvent<'_>, ctx: &SessionCtx) -> Result<HookOutcome> {
        let HookEvent::ToolAfter { output } = event else {
            return Ok(HookOutcome::Continue);
        };
        // Bytes that are not text have no line to end: a meter would corrupt them.
        if output.binary {
            return Ok(HookOutcome::Continue);
        }
        let Some(percent) = ctx.with_state(|reading: &mut Reading| {
            let percent = reading.percent?;
            let step = step_of(percent)?;
            if reading.announced.is_some_and(|announced| announced >= step) {
                return None;
            }
            reading.announced = Some(step);
            Some(percent)
        }) else {
            return Ok(HookOutcome::Continue);
        };
        let mut text = std::mem::take(&mut output.text);
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(&line(percent));
        output.set_text(text);
        Ok(HookOutcome::Continue)
    }
}

#[cfg(test)]
mod tests;
