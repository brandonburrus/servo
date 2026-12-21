//! The meter: a one-line reading of how full the context is, appended to a tool
//! result when the context first reaches each 10% step from 50% up, so the model
//! hears about a filling window without being told on every call. From 90% the
//! reading is a warning that names the command to reach for.

use async_trait::async_trait;
use servo_agent_sdk::{
    HookPhase, Result, SessionCtx, ToolAfterAnswer, ToolAfterHook, ToolAfterInput, ToolAfterPatch,
};

/// The first percentage the meter speaks at, and the width of each step after it.
const FIRST_STEP: u64 = 50;
const STEP: u64 = 10;
/// From here the percentage becomes a warning that says what to do about it.
const WARN_AT: u64 = 90;

/// What the plugin keeps for a session.
#[derive(Debug, Default)]
struct Reading {
    /// The window the announced steps were measured against. A different window
    /// re-arms the meter, so its first percentage is news again.
    window: Option<u64>,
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

/// Appends `[context N%]` to a tool result when the window first reaches a new
/// step of 10% from 50% up, and a warning in its place from 90%.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct MeterLine;

#[async_trait]
impl ToolAfterHook for MeterLine {
    /// Last in the chain, so what a redactor or another rewrite left is what is
    /// measured against and the line is the final thing the model reads.
    fn phase(&self) -> HookPhase {
        HookPhase::Last
    }

    async fn call(&self, input: ToolAfterInput, ctx: &SessionCtx) -> Result<ToolAfterAnswer> {
        let output = input.output;
        // Bytes that are not text have no line to end: a meter would corrupt them.
        if output.binary {
            return Ok(ToolAfterAnswer::unchanged());
        }
        let info = ctx.info();
        let Some(window) = info.context_window.filter(|window| *window > 0) else {
            ctx.with_state(|reading: &mut Reading| *reading = Reading::default());
            return Ok(ToolAfterAnswer::unchanged());
        };
        let used = info
            .last_usage
            .map(|usage| usage.input_tokens)
            .unwrap_or(0);
        let percent = used.saturating_mul(100) / window;
        if used == 0 {
            return Ok(ToolAfterAnswer::unchanged());
        }
        let Some(percent) = ctx.with_state(|reading: &mut Reading| {
            if reading.window != Some(window) {
                *reading = Reading {
                    window: Some(window),
                    announced: None,
                };
            }
            // A fall re-arms the meter: dropping below a step it already
            // announced means the next climb past it is news again.
            let step = step_of(percent);
            if step < reading.announced {
                reading.announced = step;
            }
            let step = step?;
            if reading.announced.is_some_and(|announced| announced >= step) {
                return None;
            }
            reading.announced = Some(step);
            Some(percent)
        }) else {
            return Ok(ToolAfterAnswer::unchanged());
        };
        let mut text = output.text;
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(&line(percent));
        Ok(ToolAfterAnswer::Continue {
            patch: Some(ToolAfterPatch::new(text)),
        })
    }
}

#[cfg(test)]
mod tests;
