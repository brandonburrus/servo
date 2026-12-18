//! The meter: a one-line reading of how full the context is, appended to tool
//! results so the model sees the window fill without having to ask.

use async_trait::async_trait;
use servo_agent_sdk::{Hook, HookEvent, HookOutcome, HookPoint, Result, SessionCtx};

/// What the plugin keeps for a session: the input tokens the last reply reported.
#[derive(Debug, Default)]
struct Reading(Option<u64>);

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
            // A provider that reports no usage says zero, which is not a context
            // of zero tokens: keep what the last honest reply said instead.
            if reply.usage.input_tokens > 0 {
                ctx.with_state(|reading: &mut Reading| {
                    reading.0 = Some(reply.usage.input_tokens);
                });
            }
        }
        Ok(HookOutcome::Continue)
    }
}

/// Appends `[context: used/limit]` to a tool result.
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
        let Some(used) = ctx.with_state(|reading: &mut Reading| reading.0) else {
            return Ok(HookOutcome::Continue);
        };
        let limit = ctx
            .context_window()
            .map_or_else(|| "?".to_owned(), |window| window.to_string());
        let mut text = std::mem::take(&mut output.text);
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(&format!("[context: {used}/{limit}]"));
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

    #[tokio::test]
    async fn a_result_carries_the_tokens_the_last_reply_reported_against_the_window() {
        let state = SessionState::new();
        state.set_context_window(Some(8000));
        let ctx = ctx(&state);
        reply(&ctx, 900).await;

        let after = metered(&ctx, output("hi")).await;

        assert_eq!(after.text, "hi\n[context: 900/8000]");
        assert_eq!(after.output_lines, 2, "the counts follow the text");
    }

    #[tokio::test]
    async fn the_newest_reply_is_the_one_measured() {
        let state = SessionState::new();
        state.set_context_window(Some(8000));
        let ctx = ctx(&state);
        reply(&ctx, 900).await;
        reply(&ctx, 1500).await;

        assert_eq!(
            metered(&ctx, output("hi")).await.text,
            "hi\n[context: 1500/8000]"
        );
    }

    #[tokio::test]
    async fn the_meter_sits_on_its_own_line_whatever_the_output_ended_with() {
        let state = SessionState::new();
        state.set_context_window(Some(10));
        let ctx = ctx(&state);
        reply(&ctx, 4).await;

        assert_eq!(
            metered(&ctx, output("hi\n")).await.text,
            "hi\n[context: 4/10]"
        );
        assert_eq!(metered(&ctx, output("")).await.text, "[context: 4/10]");
    }

    #[tokio::test]
    async fn an_unset_window_shows_the_tokens_and_a_question_mark() {
        let state = SessionState::new();
        let ctx = ctx(&state);
        reply(&ctx, 900).await;

        assert_eq!(
            metered(&ctx, output("hi")).await.text,
            "hi\n[context: 900/?]"
        );
    }

    #[tokio::test]
    async fn nothing_is_added_before_a_reply_has_reported_its_usage() {
        let state = SessionState::new();
        state.set_context_window(Some(8000));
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
    async fn bytes_that_are_not_text_are_left_alone() {
        let state = SessionState::new();
        state.set_context_window(Some(8000));
        let ctx = ctx(&state);
        reply(&ctx, 900).await;
        let mut binary = output("<binary output, 900 bytes>");
        binary.binary = true;

        assert_eq!(
            metered(&ctx, binary).await.text,
            "<binary output, 900 bytes>"
        );
    }

    #[tokio::test]
    async fn one_sessions_reading_is_not_anothers() {
        let first = SessionState::new();
        let second = SessionState::new();
        first.set_context_window(Some(8000));
        second.set_context_window(Some(8000));
        reply(&ctx(&first), 900).await;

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
