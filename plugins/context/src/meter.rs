//! The meter: a one-line reading of how full the context is, appended to a tool
//! result when the context first reaches each 10% step from 50% up, so the model
//! hears about a filling window without being told on every call. From 85%, a step of
//! its own, the reading is a warning that names the command to reach for: before
//! automatic compaction starts, at 90% by default, so the model has a chance to
//! choose what goes. The first result
//! after a request the endpoint refused for being too long says so in place of
//! the percentage, whatever the window's fullness.

use async_trait::async_trait;
use servo_agent_plugin_sdk::{
    HookPhase, ModelResponseAnswer, ModelResponseHook, ModelResponseInput, Result, SessionCtx,
    ToolAfterAnswer, ToolAfterHook, ToolAfterInput, ToolAfterPatch,
};

/// The first percentage the meter speaks at, and the width of each step after it.
const FIRST_STEP: u64 = 50;
const STEP: u64 = 10;
/// From here the percentage becomes a warning that says what to do about it.
const WARN_AT: u64 = 85;

/// What the plugin keeps for a session.
#[derive(Debug, Default)]
struct Reading {
    /// The window the announced steps were measured against. A different window
    /// re-arms the meter, so its first percentage is news again.
    window: Option<u64>,
    /// The highest step the model has been told about since the context last
    /// fell below it.
    announced: Option<u64>,
    /// Set by the reply that followed a request the endpoint refused for being
    /// too long, until a result has said so.
    ///
    /// A refusal is a failure with no reply, so no reply hook sees it, and the
    /// reply after it clears the flag the session publishes. The session hands
    /// that reply's hooks the flag one last time, and this is where it is kept
    /// until a tool result can carry it. The model that is told is the one whose
    /// context was too long, one result later than the failure.
    refused: bool,
}

/// The step a percentage sits in: 50 for 50 to 59, 60 for 60 to 69, and so on, with
/// one more where the warning starts, so it is not held back until the next ten.
/// Below the first step there is none.
fn step_of(percent: u64) -> Option<u64> {
    let ten = percent / STEP * STEP;
    (percent >= FIRST_STEP).then_some(if percent >= WARN_AT {
        ten.max(WARN_AT)
    } else {
        ten
    })
}

/// The line for a window `percent` full.
fn line(percent: u64) -> String {
    if percent >= WARN_AT {
        format!(
            "[context is at {percent}%, use the context command to drop or summarize old \
             messages; try context --help]"
        )
    } else {
        format!("[context {percent}%]")
    }
}

/// The line for a reply that followed a refusal for length. It names the cause
/// and the command, the way the warning does, and no percentage: the refused
/// request reported none.
const REFUSED_LINE: &str = "[the endpoint refused the last request as too long for the model, \
     use the context command to drop or summarize old messages; try context --help]";

/// Keeps the refusal a reply recovered from until a tool result can carry it.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct RefusalNote;

#[async_trait]
impl ModelResponseHook for RefusalNote {
    async fn call(
        &self,
        _input: ModelResponseInput,
        ctx: &SessionCtx,
    ) -> Result<ModelResponseAnswer> {
        if ctx.rejected_for_length() {
            ctx.with_state(|reading: &mut Reading| reading.refused = true);
        }
        Ok(ModelResponseAnswer::Continue)
    }
}
/// Appends `[context N%]` to a tool result when the window first reaches a new
/// step of 10% from 50% up, and a warning in its place from 85%.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct MeterLine;

/// The percentage to announce, when the context has reached a step the model has
/// not been told about.
fn newly_reached(ctx: &SessionCtx) -> Option<u64> {
    let info = ctx.info();
    let Some(window) = info.context_window.filter(|window| *window > 0) else {
        ctx.with_state(|reading: &mut Reading| *reading = Reading::default());
        return None;
    };
    let used = info.last_usage.map(|usage| usage.input_tokens).unwrap_or(0);
    let percent = used.saturating_mul(100) / window;
    if used == 0 {
        return None;
    }
    ctx.with_state(|reading: &mut Reading| {
        if reading.window != Some(window) {
            *reading = Reading {
                window: Some(window),
                announced: None,
                refused: reading.refused,
            };
        }
        // A fall re-arms the meter: dropping below a step it already announced
        // means the next climb past it is news again.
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
    })
}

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
        // The first result after a refusal says so whatever the percentage is, and
        // in the percentage's place: one line, and the step it would have used
        // stays unannounced, so the window's fullness is still news afterwards.
        let refused = ctx.with_state(|reading: &mut Reading| std::mem::take(&mut reading.refused));
        let line = if refused {
            REFUSED_LINE.to_owned()
        } else if let Some(percent) = newly_reached(ctx) {
            line(percent)
        } else {
            return Ok(ToolAfterAnswer::unchanged());
        };
        let mut text = output.text;
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(&line);
        Ok(ToolAfterAnswer::Continue {
            patch: Some(ToolAfterPatch::new(text)),
        })
    }
}

#[cfg(test)]
mod tests;
