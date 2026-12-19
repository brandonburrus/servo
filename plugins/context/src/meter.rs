//! The meter: a one-line reading of how full the context is, appended to a tool
//! result when the context first reaches each 10% step from 50% up, so the model
//! hears about a filling window without being told on every call. From 90% the
//! reading is a warning that names the command to reach for. The first result
//! after a request the endpoint refused for being too long says so in place of
//! the percentage, whatever the window's fullness.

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

/// The line for a reply that followed a refusal for length. It names the cause
/// and the command, the way the warning does, and no percentage: the refused
/// request reported none.
const REFUSED_LINE: &str = "[the endpoint refused the last request as too long for the model, \
     use the `context` command to drop or summarize old messages; try `context --help`]";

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
            // Before the window is looked at: a refusal for length is most likely
            // where the window was never stated.
            if ctx.rejected_for_length() {
                ctx.with_state(|reading: &mut Reading| reading.refused = true);
            }
            // A provider that reports no usage says zero, which is not a context
            // of zero tokens: keep what the last honest reply said instead.
            let used = reply.usage.input_tokens;
            // No window, no percentage: `context usage` says the window is unset. What
            // was worked out against a window the session no longer has is dropped
            // with it, and so is what the model was told about it, so a window that
            // comes back is announced afresh.
            let Some(window) = ctx.context_window().filter(|window| *window > 0) else {
                ctx.with_state(|reading: &mut Reading| {
                    *reading = Reading {
                        refused: reading.refused,
                        ..Reading::default()
                    };
                });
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
        // The first result after a refusal says so whatever the percentage is, and
        // in the percentage's place: one line, and the step it would have used
        // stays unannounced, so the window's fullness is still news afterwards.
        let Some(line) = ctx.with_state(|reading: &mut Reading| {
            if std::mem::take(&mut reading.refused) {
                return Some(REFUSED_LINE.to_owned());
            }
            let percent = reading.percent?;
            let step = step_of(percent)?;
            if reading.announced.is_some_and(|announced| announced >= step) {
                return None;
            }
            reading.announced = Some(step);
            Some(line(percent))
        }) else {
            return Ok(HookOutcome::Continue);
        };
        let mut text = std::mem::take(&mut output.text);
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(&line);
        output.set_text(text);
        Ok(HookOutcome::Continue)
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use servo_agent_sdk::{
        BashOutput, CallId, FinishReason, ModelReply, SessionId, SessionState, Usage,
    };

    use super::*;

    fn ctx(state: &SessionState) -> SessionCtx {
        state.ctx(&SessionId::from("sess_1"), Path::new("/work"), "context")
    }

    fn output(text: &str) -> BashOutput {
        BashOutput {
            call_id: CallId::from("call_1"),
            exit_code: Some(0),
            signal: None,
            timed_out: false,
            interrupted: false,
            duration_ms: 3,
            text: text.to_owned(),
            truncated: false,
            output_path: None,
            output_bytes: text.len() as u64,
            output_lines: text.lines().count() as u64,
            binary: false,
        }
    }

    async fn reply(ctx: &SessionCtx, input_tokens: u64) {
        let reply = ModelReply {
            text: "ok".to_owned(),
            tool_calls: Vec::new(),
            finish_reason: FinishReason::new(FinishReason::STOP),
            usage: Usage {
                input_tokens,
                output_tokens: 1,
                cached_tokens: None,
                cache_write_tokens: None,
                reasoning_tokens: None,
            },
        };
        let outcome = RecordUsage
            .call(&mut HookEvent::ModelResponse { reply: &reply }, ctx)
            .await
            .expect("the hook answers");
        assert_eq!(outcome, HookOutcome::Continue);
    }

    async fn metered(ctx: &SessionCtx, mut output: BashOutput) -> BashOutput {
        let outcome = MeterLine
            .call(
                &mut HookEvent::ToolAfter {
                    output: &mut output,
                },
                ctx,
            )
            .await
            .expect("the hook answers");
        assert_eq!(outcome, HookOutcome::Continue);
        output
    }

    /// A session on an 8000 token window, so a reply's tokens read as percent / 100 * 8000.
    fn session() -> SessionState {
        let state = SessionState::new();
        state.set_context_window(Some(8000));
        state
    }

    #[tokio::test]
    async fn a_result_stays_clean_below_half_the_window() {
        let state = session();
        let ctx = ctx(&state);
        reply(&ctx, 3999).await;

        assert_eq!(metered(&ctx, output("hi")).await.text, "hi");
    }

    #[tokio::test]
    async fn the_meter_first_speaks_at_half_the_window_as_a_percentage() {
        let state = session();
        let ctx = ctx(&state);
        reply(&ctx, 4000).await;

        let after = metered(&ctx, output("hi")).await;

        assert_eq!(after.text, "hi\n[context 50%]");
        assert_eq!(after.output_lines, 2, "the counts follow the text");
    }

    #[tokio::test]
    async fn a_step_is_announced_once_however_many_results_follow() {
        let state = session();
        let ctx = ctx(&state);
        reply(&ctx, 4400).await;

        assert_eq!(metered(&ctx, output("a")).await.text, "a\n[context 55%]");
        assert_eq!(metered(&ctx, output("b")).await.text, "b");

        reply(&ctx, 4700).await;
        assert_eq!(
            metered(&ctx, output("c")).await.text,
            "c",
            "58% is still the 50% step"
        );
    }

    #[tokio::test]
    async fn crossing_into_the_next_step_reports_the_actual_percentage() {
        let state = session();
        let ctx = ctx(&state);
        reply(&ctx, 4000).await;
        metered(&ctx, output("a")).await;
        reply(&ctx, 5040).await;

        assert_eq!(metered(&ctx, output("b")).await.text, "b\n[context 63%]");
    }

    #[tokio::test]
    async fn jumping_over_steps_announces_once_at_the_percentage_reached() {
        let state = session();
        let ctx = ctx(&state);
        reply(&ctx, 3000).await;
        assert_eq!(metered(&ctx, output("a")).await.text, "a");
        reply(&ctx, 6600).await;

        assert_eq!(metered(&ctx, output("b")).await.text, "b\n[context 82%]");
        assert_eq!(metered(&ctx, output("c")).await.text, "c");
    }

    #[tokio::test]
    async fn falling_below_half_lets_the_meter_speak_again_on_the_way_back_up() {
        let state = session();
        let ctx = ctx(&state);
        reply(&ctx, 6800).await;
        assert_eq!(metered(&ctx, output("a")).await.text, "a\n[context 85%]");
        reply(&ctx, 2000).await;
        assert_eq!(metered(&ctx, output("b")).await.text, "b");
        reply(&ctx, 4400).await;

        assert_eq!(metered(&ctx, output("c")).await.text, "c\n[context 55%]");
    }

    #[tokio::test]
    async fn falling_within_the_band_waits_for_the_next_step_up() {
        let state = session();
        let ctx = ctx(&state);
        reply(&ctx, 6800).await;
        metered(&ctx, output("a")).await;
        reply(&ctx, 5000).await;
        assert_eq!(metered(&ctx, output("b")).await.text, "b", "62% was a fall");
        reply(&ctx, 5200).await;
        assert_eq!(
            metered(&ctx, output("c")).await.text,
            "c",
            "65% is the same step"
        );
        reply(&ctx, 5700).await;

        assert_eq!(metered(&ctx, output("d")).await.text, "d\n[context 71%]");
    }

    fn warning(percent: u64) -> String {
        format!(
            "[context is at {percent}%, use the `context` command to drop or summarize old \
             messages; try `context --help`]"
        )
    }

    #[tokio::test]
    async fn the_last_plain_percentage_is_eighty_nine() {
        let state = session();
        let ctx = ctx(&state);
        reply(&ctx, 7199).await;

        assert_eq!(metered(&ctx, output("hi")).await.text, "hi\n[context 89%]");
    }

    #[tokio::test]
    async fn at_ninety_percent_the_percentage_becomes_a_warning_naming_the_command() {
        let state = session();
        let ctx = ctx(&state);
        reply(&ctx, 7200).await;

        assert_eq!(
            metered(&ctx, output("hi")).await.text,
            format!("hi\n{}", warning(90))
        );
    }

    #[tokio::test]
    async fn the_warning_reports_the_actual_percentage_and_speaks_once_per_step() {
        let state = session();
        let ctx = ctx(&state);
        reply(&ctx, 7600).await;
        assert_eq!(
            metered(&ctx, output("a")).await.text,
            format!("a\n{}", warning(95))
        );
        assert_eq!(metered(&ctx, output("b")).await.text, "b");
        reply(&ctx, 7800).await;
        assert_eq!(
            metered(&ctx, output("c")).await.text,
            "c",
            "97% is the same step"
        );
    }

    #[tokio::test]
    async fn a_context_at_or_past_the_window_warns_with_more_than_a_hundred_percent() {
        let state = session();
        let ctx = ctx(&state);
        reply(&ctx, 7200).await;
        metered(&ctx, output("a")).await;
        reply(&ctx, 8320).await;

        assert_eq!(
            metered(&ctx, output("hi")).await.text,
            format!("hi\n{}", warning(104)),
            "the 100% step is announced after the 90% one"
        );
    }

    #[tokio::test]
    async fn the_warning_gives_way_to_plain_percentages_when_the_window_shrinks() {
        let state = session();
        let ctx = ctx(&state);
        reply(&ctx, 7600).await;
        metered(&ctx, output("a")).await;
        reply(&ctx, 4400).await;
        metered(&ctx, output("b")).await;
        reply(&ctx, 5600).await;

        assert_eq!(metered(&ctx, output("c")).await.text, "c\n[context 70%]");
    }

    #[tokio::test]
    async fn the_meter_sits_on_its_own_line_whatever_the_output_ended_with() {
        let state = SessionState::new();
        state.set_context_window(Some(10));
        let ctx = ctx(&state);
        reply(&ctx, 6).await;

        assert_eq!(
            metered(&ctx, output("hi\n")).await.text,
            "hi\n[context 60%]"
        );
        reply(&ctx, 7).await;
        assert_eq!(metered(&ctx, output("")).await.text, "[context 70%]");
    }

    fn refusal_line() -> &'static str {
        "[the endpoint refused the last request as too long for the model, use the `context` \
         command to drop or summarize old messages; try `context --help`]"
    }

    /// A reply that follows a refusal for length, as the session shows it to the
    /// hooks: the flag is still set while the reply is read, and cleared after.
    async fn recovered(state: &SessionState, ctx: &SessionCtx, input_tokens: u64) {
        state.set_rejected_for_length(true);
        reply(ctx, input_tokens).await;
        state.set_rejected_for_length(false);
    }

    /// The refusal produced no reply, so the next reply is the first thing the
    /// meter can attach it to, and it speaks whatever percentage that reply left.
    #[tokio::test]
    async fn the_first_result_after_a_refusal_for_length_names_it_below_every_step() {
        let state = session();
        let ctx = ctx(&state);
        recovered(&state, &ctx, 800).await;

        let after = metered(&ctx, output("hi")).await;

        assert_eq!(after.text, format!("hi\n{}", refusal_line()));
        assert_eq!(after.output_lines, 2, "the counts follow the text");
        assert_eq!(
            metered(&ctx, output("again")).await.text,
            "again",
            "it is said once"
        );
    }

    #[tokio::test]
    async fn a_refusal_for_length_is_named_even_when_the_window_is_not_set() {
        let state = SessionState::new();
        let ctx = ctx(&state);
        recovered(&state, &ctx, 800).await;

        assert_eq!(
            metered(&ctx, output("hi")).await.text,
            format!("hi\n{}", refusal_line())
        );
    }

    #[tokio::test]
    async fn a_reply_that_follows_no_refusal_is_not_told_of_one() {
        let state = session();
        let ctx = ctx(&state);
        reply(&ctx, 800).await;

        assert_eq!(metered(&ctx, output("hi")).await.text, "hi");
    }

    /// The refusal line is one line, and it does not use up a step: the percentage
    /// the window is at is still news at the next result.
    #[tokio::test]
    async fn the_refusal_line_does_not_use_up_the_percentage_step() {
        let state = session();
        let ctx = ctx(&state);
        recovered(&state, &ctx, 7600).await;

        assert_eq!(
            metered(&ctx, output("a")).await.text,
            format!("a\n{}", refusal_line())
        );
        assert_eq!(
            metered(&ctx, output("b")).await.text,
            format!("b\n{}", warning(95))
        );
    }

    /// Bytes that are not text cannot take a line, so the refusal waits for a
    /// result that can.
    #[tokio::test]
    async fn a_binary_result_leaves_the_refusal_for_the_next_result() {
        let state = session();
        let ctx = ctx(&state);
        recovered(&state, &ctx, 800).await;
        let mut bytes = output("");
        bytes.binary = true;
        assert_eq!(metered(&ctx, bytes).await.text, "");

        assert_eq!(
            metered(&ctx, output("hi")).await.text,
            format!("hi\n{}", refusal_line())
        );
    }

    #[tokio::test]
    async fn an_unset_window_has_no_percentage_to_show() {
        let state = SessionState::new();
        let ctx = ctx(&state);
        reply(&ctx, 900_000).await;

        assert_eq!(metered(&ctx, output("hi")).await.text, "hi");
    }

    /// A `/model` switch or a `/reload` can leave the window unknown. A percentage
    /// worked out against the old model's window says nothing about the new one, so
    /// it must not be reported on the next result.
    #[tokio::test]
    async fn a_window_that_becomes_unknown_takes_the_old_percentage_with_it() {
        let state = session();
        let ctx = ctx(&state);
        reply(&ctx, 7000).await;

        state.set_context_window(None);
        reply(&ctx, 7000).await;

        assert_eq!(
            metered(&ctx, output("hi")).await.text,
            "hi",
            "87% of a window that is no longer the model's is not news"
        );
    }

    /// Losing the window re-arms the meter: the steps announced against the old
    /// window do not hold the new one back once its window is known.
    #[tokio::test]
    async fn the_meter_is_rearmed_when_the_window_comes_back() {
        let state = session();
        let ctx = ctx(&state);
        reply(&ctx, 7000).await;
        assert_eq!(metered(&ctx, output("hi")).await.text, "hi\n[context 87%]");

        state.set_context_window(None);
        reply(&ctx, 7000).await;
        state.set_context_window(Some(8000));
        reply(&ctx, 7000).await;

        assert_eq!(
            metered(&ctx, output("hi")).await.text,
            "hi\n[context 87%]",
            "a different model's window is a new thing to announce"
        );
    }

    #[tokio::test]
    async fn nothing_is_added_before_a_reply_has_reported_its_usage() {
        let state = session();
        let ctx = ctx(&state);

        assert_eq!(metered(&ctx, output("hi")).await.text, "hi");

        reply(&ctx, 0).await;
        assert_eq!(
            metered(&ctx, output("hi")).await.text,
            "hi",
            "a provider that reports no usage is not a context of zero tokens"
        );
    }

    #[tokio::test]
    async fn a_reply_that_reports_no_usage_keeps_the_last_honest_reading() {
        let state = session();
        let ctx = ctx(&state);
        reply(&ctx, 4400).await;
        reply(&ctx, 0).await;

        assert_eq!(metered(&ctx, output("hi")).await.text, "hi\n[context 55%]");
    }

    #[tokio::test]
    async fn bytes_that_are_not_text_are_left_alone() {
        let state = session();
        let ctx = ctx(&state);
        reply(&ctx, 4400).await;
        let mut binary = output("<binary output, 900 bytes>");
        binary.binary = true;

        assert_eq!(
            metered(&ctx, binary).await.text,
            "<binary output, 900 bytes>"
        );
    }

    #[tokio::test]
    async fn one_sessions_reading_is_not_anothers() {
        let first = session();
        let second = session();
        reply(&ctx(&first), 4400).await;

        assert_eq!(
            metered(&ctx(&second), output("hi")).await.text,
            "hi",
            "the second session has seen no reply"
        );
    }

    #[test]
    fn the_meter_runs_after_the_hooks_that_rewrite_output() {
        assert_eq!(RecordUsage.point(), HookPoint::ModelResponse);
        assert_eq!(MeterLine.point(), HookPoint::ToolAfter);
        assert!(MeterLine.priority() > 0, "a redactor must have run first");
    }
}
