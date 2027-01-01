use std::path::Path;
use std::sync::Arc;

use servo_agent_plugin_sdk::host::SessionState;
use servo_agent_plugin_sdk::{
    BashOutput, CallId, FinishReason, HookPhase, HookPoint, ModelReply, RegisteredHook, SessionCtx,
    SessionId, ToolAfterAnswer, Usage,
};

use super::*;

fn ctx(state: &SessionState) -> SessionCtx {
    state.ctx(&SessionId::from("sess_1"), Path::new("/work"), "context")
}

fn output(text: &str) -> BashOutput {
    BashOutput::new(
        CallId::from("call_1"),
        Some(0),
        None,
        false,
        false,
        3,
        text.to_owned(),
        false,
        None,
        text.len() as u64,
        text.lines().count() as u64,
        false,
    )
}

fn set_window(state: &SessionState, window: Option<u64>) {
    let ctx = ctx(state);
    let mut view = ctx.info();
    view.context_window = window;
    state.set_view(view);
}

fn reply(state: &SessionState, input_tokens: u64) {
    let ctx = ctx(state);
    let mut view = ctx.info();
    if input_tokens > 0 {
        view.last_usage = Some(Usage::new(input_tokens, 1, None, None));
    }
    state.set_view(view);
}

async fn metered(ctx: &SessionCtx, mut output: BashOutput) -> BashOutput {
    let answer = ToolAfterHook::call(&MeterLine, ToolAfterInput::new(output.clone()), ctx)
        .await
        .expect("the hook answers");
    if let ToolAfterAnswer::Continue { patch: Some(patch) } = answer {
        output.set_text(patch.text);
    }
    output
}

/// A session on an 8000 token window, so a reply's tokens read as percent / 100 * 8000.
fn session() -> SessionState {
    let state = SessionState::new();
    set_window(&state, Some(8000));
    state
}

#[tokio::test]
async fn a_result_stays_clean_below_half_the_window() {
    let state = session();
    let ctx = ctx(&state);
    reply(&state, 3999);

    assert_eq!(metered(&ctx, output("hi")).await.text, "hi");
}

#[tokio::test]
async fn the_meter_first_speaks_at_half_the_window_as_a_percentage() {
    let state = session();
    let ctx = ctx(&state);
    reply(&state, 4000);

    let after = metered(&ctx, output("hi")).await;

    assert_eq!(after.text, "hi\n[context 50%]");
    assert_eq!(after.output_lines, 2, "the counts follow the text");
}

#[tokio::test]
async fn a_step_is_announced_once_however_many_results_follow() {
    let state = session();
    let ctx = ctx(&state);
    reply(&state, 4400);

    assert_eq!(metered(&ctx, output("a")).await.text, "a\n[context 55%]");
    assert_eq!(metered(&ctx, output("b")).await.text, "b");

    reply(&state, 4700);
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
    reply(&state, 4000);
    metered(&ctx, output("a")).await;
    reply(&state, 5040);

    assert_eq!(metered(&ctx, output("b")).await.text, "b\n[context 63%]");
}

#[tokio::test]
async fn jumping_over_steps_announces_once_at_the_percentage_reached() {
    let state = session();
    let ctx = ctx(&state);
    reply(&state, 3000);
    assert_eq!(metered(&ctx, output("a")).await.text, "a");
    reply(&state, 6600);

    assert_eq!(metered(&ctx, output("b")).await.text, "b\n[context 82%]");
    assert_eq!(metered(&ctx, output("c")).await.text, "c");
}

#[tokio::test]
async fn falling_below_half_lets_the_meter_speak_again_on_the_way_back_up() {
    let state = session();
    let ctx = ctx(&state);
    reply(&state, 6400);
    assert_eq!(metered(&ctx, output("a")).await.text, "a\n[context 80%]");
    reply(&state, 2000);
    assert_eq!(metered(&ctx, output("b")).await.text, "b");
    reply(&state, 4400);

    assert_eq!(metered(&ctx, output("c")).await.text, "c\n[context 55%]");
}

#[tokio::test]
async fn falling_within_the_band_waits_for_the_next_step_up() {
    let state = session();
    let ctx = ctx(&state);
    reply(&state, 6800);
    metered(&ctx, output("a")).await;
    reply(&state, 5000);
    assert_eq!(metered(&ctx, output("b")).await.text, "b", "62% was a fall");
    reply(&state, 5200);
    assert_eq!(
        metered(&ctx, output("c")).await.text,
        "c",
        "65% is the same step"
    );
    reply(&state, 5700);

    assert_eq!(metered(&ctx, output("d")).await.text, "d\n[context 71%]");
}

fn warning(percent: u64) -> String {
    format!(
        "[context is at {percent}%, use the context command to drop or summarize old \
             messages; try context --help]"
    )
}

#[tokio::test]
async fn the_last_plain_percentage_is_eighty_four() {
    let state = session();
    let ctx = ctx(&state);
    reply(&state, 6799);

    assert_eq!(metered(&ctx, output("hi")).await.text, "hi\n[context 84%]");
}

/// The warning is not held back until the next ten: a model already told of 80%
/// hears it at 85%, and again at 90%.
#[tokio::test]
async fn the_warning_is_a_step_of_its_own_between_eighty_and_ninety() {
    let state = session();
    let ctx = ctx(&state);
    reply(&state, 6400);
    assert_eq!(metered(&ctx, output("a")).await.text, "a\n[context 80%]");
    reply(&state, 6800);
    assert_eq!(
        metered(&ctx, output("b")).await.text,
        format!("b\n{}", warning(85))
    );
    reply(&state, 7120);
    assert_eq!(
        metered(&ctx, output("c")).await.text,
        "c",
        "89% is the same step"
    );
    reply(&state, 7200);
    assert_eq!(
        metered(&ctx, output("d")).await.text,
        format!("d\n{}", warning(90))
    );
}

#[tokio::test]
async fn at_eighty_five_percent_the_percentage_becomes_a_warning_naming_the_command() {
    let state = session();
    let ctx = ctx(&state);
    reply(&state, 6800);

    assert_eq!(
        metered(&ctx, output("hi")).await.text,
        format!("hi\n{}", warning(85))
    );
}

#[tokio::test]
async fn the_warning_reports_the_actual_percentage_and_speaks_once_per_step() {
    let state = session();
    let ctx = ctx(&state);
    reply(&state, 7600);
    assert_eq!(
        metered(&ctx, output("a")).await.text,
        format!("a\n{}", warning(95))
    );
    assert_eq!(metered(&ctx, output("b")).await.text, "b");
    reply(&state, 7800);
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
    reply(&state, 7200);
    metered(&ctx, output("a")).await;
    reply(&state, 8320);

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
    reply(&state, 7600);
    metered(&ctx, output("a")).await;
    reply(&state, 4400);
    metered(&ctx, output("b")).await;
    reply(&state, 5600);

    assert_eq!(metered(&ctx, output("c")).await.text, "c\n[context 70%]");
}

#[tokio::test]
async fn the_meter_sits_on_its_own_line_whatever_the_output_ended_with() {
    let state = SessionState::new();
    set_window(&state, Some(10));
    let ctx = ctx(&state);
    reply(&state, 6);

    assert_eq!(
        metered(&ctx, output("hi\n")).await.text,
        "hi\n[context 60%]"
    );
    reply(&state, 7);
    assert_eq!(metered(&ctx, output("")).await.text, "[context 70%]");
}

fn refusal_line() -> &'static str {
    "[the endpoint refused the last request as too long for the model, use the context \
     command to drop or summarize old messages; try context --help]"
}

/// A reply that follows a refusal for length, as the session shows it to the
/// hooks: the flag is still set while the reply is read, and cleared after.
async fn recovered(state: &SessionState, ctx: &SessionCtx, input_tokens: u64) {
    state.set_rejected_for_length(true);
    reply(state, input_tokens);
    ModelResponseHook::call(
        &RefusalNote,
        ModelResponseInput::new(ModelReply::new(
            "ok".to_owned(),
            Vec::new(),
            FinishReason::new(FinishReason::STOP),
            Usage::default(),
        )),
        ctx,
    )
    .await
    .expect("the hook answers");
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
    reply(&state, 800);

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
    reply(&state, 900_000);

    assert_eq!(metered(&ctx, output("hi")).await.text, "hi");
}

/// A `/model` switch or a `/reload` can leave the window unknown. A percentage
/// worked out against the old model's window says nothing about the new one, so
/// it must not be reported on the next result.
#[tokio::test]
async fn a_window_that_becomes_unknown_takes_the_old_percentage_with_it() {
    let state = session();
    let ctx = ctx(&state);
    reply(&state, 7000);

    set_window(&state, None);
    reply(&state, 7000);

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
    reply(&state, 6600);
    assert_eq!(metered(&ctx, output("hi")).await.text, "hi\n[context 82%]");

    set_window(&state, None);
    reply(&state, 6600);
    assert_eq!(metered(&ctx, output("gone")).await.text, "gone");
    set_window(&state, Some(8000));
    reply(&state, 6600);

    assert_eq!(
        metered(&ctx, output("hi")).await.text,
        "hi\n[context 82%]",
        "a different model's window is a new thing to announce"
    );
}

#[tokio::test]
async fn nothing_is_added_before_a_reply_has_reported_its_usage() {
    let state = session();
    let ctx = ctx(&state);

    assert_eq!(metered(&ctx, output("hi")).await.text, "hi");

    reply(&state, 0);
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
    reply(&state, 4400);
    reply(&state, 0);

    assert_eq!(metered(&ctx, output("hi")).await.text, "hi\n[context 55%]");
}

#[tokio::test]
async fn bytes_that_are_not_text_are_left_alone() {
    let state = session();
    let ctx = ctx(&state);
    reply(&state, 4400);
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
    reply(&first, 4400);

    assert_eq!(
        metered(&ctx(&second), output("hi")).await.text,
        "hi",
        "the second session has seen no reply"
    );
}

#[test]
fn the_meter_runs_after_the_hooks_that_rewrite_output() {
    let meter = RegisteredHook::tool_after("context", Arc::new(MeterLine));
    assert_eq!(meter.point(), HookPoint::ToolAfter);
    assert_eq!(meter.phase(), HookPhase::Last);
}
