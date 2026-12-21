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
mod tests {
    use std::path::Path;
    use std::sync::{Arc, Mutex};

    use servo_agent_sdk::{
        ContextEdit, FinishReason, ModelReply, SessionHandle, SessionId, SessionState, TurnId,
        Usage,
    };

    use super::*;
    use crate::compact::fake::{Fake, Summarizer, conversation};

    /// One session's state, a handle on `fake`, and what its warnings said.
    struct Rig {
        state: SessionState,
        ctx: SessionCtx,
        warnings: Arc<Mutex<Vec<String>>>,
        fake: Arc<Fake>,
    }

    fn rig(window: Option<u64>, summarizer: Summarizer) -> Rig {
        let fake = Fake::new(conversation(), summarizer);
        let state = SessionState::new();
        state.set_context_window(window);
        let handle: Arc<dyn SessionHandle> = fake.clone();
        state.set_session_handle(Some(handle));
        let warnings = Arc::new(Mutex::new(Vec::new()));
        let heard = Arc::clone(&warnings);
        state.set_warner(Arc::new(move |plugin: &str, message: &str| {
            heard.lock().unwrap().push(format!("{plugin}: {message}"));
        }));
        let ctx = state.ctx(&SessionId::from("sess_1"), Path::new("/work"), "compaction");
        Rig {
            state,
            ctx,
            warnings,
            fake,
        }
    }

    async fn replied(ctx: &SessionCtx, input_tokens: u64) {
        let reply = ModelReply {
            text: "ok".to_owned(),
            tool_calls: Vec::new(),
            finish_reason: FinishReason::new(FinishReason::STOP),
            usage: Usage {
                input_tokens,
                output_tokens: 1,
                cached_tokens: None,
                cache_write_tokens: None,
            },
        };
        RecordUsage
            .call(&mut HookEvent::ModelResponse { reply: &reply }, ctx)
            .await
            .expect("the hook answers");
    }

    async fn turn_starts(rig: &Rig, threshold_percent: u8) -> HookOutcome {
        let turn = TurnId::from("turn_9");
        AutoCompact { threshold_percent }
            .call(
                &mut HookEvent::TurnStart {
                    turn: &turn,
                    messages: &[],
                },
                &rig.ctx,
            )
            .await
            .expect("the hook answers")
    }

    fn compacted(rig: &Rig) -> bool {
        !rig.fake.edits.lock().unwrap().is_empty()
    }

    #[tokio::test]
    async fn a_context_past_the_threshold_is_compacted_and_the_person_is_told() {
        let rig = rig(
            Some(8000),
            Summarizer::Answers("the work so far".to_owned()),
        );
        replied(&rig.ctx, 6500).await;

        let outcome = turn_starts(&rig, 80).await;

        assert_eq!(outcome, HookOutcome::Continue, "the turn runs on");
        assert!(compacted(&rig));
        let warnings = rig.warnings.lock().unwrap();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].starts_with("compaction: compacted 4 messages"),
            "{warnings:?}"
        );
    }

    /// The reading described a context that no longer exists. Until a reply measures
    /// the compacted one, a later turn start has nothing to act on, even if that reply
    /// reports no usage and the old figure would still read as over the threshold.
    #[tokio::test]
    async fn after_a_compaction_the_old_reading_is_forgotten_until_a_reply_measures_again() {
        let rig = rig(
            Some(8000),
            Summarizer::Answers("the work so far".to_owned()),
        );
        replied(&rig.ctx, 7900).await;
        turn_starts(&rig, 80).await;
        assert!(compacted(&rig));

        let reading = rig
            .ctx
            .with_state(|reading: &mut Reading| reading.input_tokens);
        assert_eq!(reading, None, "the pre-compaction count is gone");

        replied(&rig.ctx, 0).await;
        assert_eq!(
            rig.ctx
                .with_state(|reading: &mut Reading| reading.input_tokens),
            None,
            "a reply that reports nothing does not bring it back"
        );

        replied(&rig.ctx, 3000).await;
        assert_eq!(
            rig.ctx
                .with_state(|reading: &mut Reading| reading.input_tokens),
            Some(3000),
            "a fresh measurement does"
        );
    }

    /// A compaction that failed changed nothing, so the reading is still the best
    /// description of the context.
    #[tokio::test]
    async fn a_failed_compaction_keeps_the_reading() {
        let rig = rig(Some(8000), Summarizer::Fails("no route".to_owned()));
        replied(&rig.ctx, 7900).await;

        turn_starts(&rig, 80).await;

        assert_eq!(
            rig.ctx
                .with_state(|reading: &mut Reading| reading.input_tokens),
            Some(7900)
        );
    }

    #[tokio::test]
    async fn the_threshold_is_inclusive_and_below_it_nothing_happens() {
        let at = rig(Some(1000), Summarizer::Answers("s".to_owned()));
        replied(&at.ctx, 800).await;
        turn_starts(&at, 80).await;
        assert!(compacted(&at), "exactly 80% compacts");

        let below = rig(Some(1000), Summarizer::Answers("s".to_owned()));
        replied(&below.ctx, 799).await;
        turn_starts(&below, 80).await;
        assert!(!compacted(&below));
        assert!(below.warnings.lock().unwrap().is_empty());
        assert!(
            below.fake.specs.lock().unwrap().is_empty(),
            "no summarizer was started"
        );
    }

    #[tokio::test]
    async fn a_summarizer_that_fails_changes_nothing_and_never_stops_the_turn() {
        let rig = rig(Some(8000), Summarizer::Fails("no route".to_owned()));
        replied(&rig.ctx, 7900).await;

        let outcome = turn_starts(&rig, 80).await;

        assert_eq!(outcome, HookOutcome::Continue);
        assert!(!compacted(&rig));
        let warnings = rig.warnings.lock().unwrap();
        assert!(
            warnings[0].contains("changed nothing") && warnings[0].contains("no route"),
            "{warnings:?}"
        );
    }

    #[tokio::test]
    async fn with_no_usage_yet_the_turn_starts_without_a_word() {
        let rig = rig(Some(8000), Summarizer::Answers("s".to_owned()));

        turn_starts(&rig, 80).await;

        assert!(!compacted(&rig));
        assert!(rig.warnings.lock().unwrap().is_empty());

        replied(&rig.ctx, 0).await;
        turn_starts(&rig, 80).await;
        assert!(
            !compacted(&rig),
            "a provider that reports zero is not a full context"
        );
    }

    #[tokio::test]
    async fn an_unknown_window_is_warned_about_once_and_never_guessed() {
        let rig = rig(None, Summarizer::Answers("s".to_owned()));
        replied(&rig.ctx, 7900).await;

        turn_starts(&rig, 80).await;
        turn_starts(&rig, 80).await;
        turn_starts(&rig, 80).await;

        assert!(!compacted(&rig));
        {
            let warnings = rig.warnings.lock().unwrap();
            assert_eq!(warnings.len(), 1, "once: {warnings:?}");
            assert!(warnings[0].contains("context_window"), "{warnings:?}");
        }

        rig.state.set_context_window(Some(8000));
        turn_starts(&rig, 80).await;
        assert!(compacted(&rig), "a window that appears is used");
    }

    #[tokio::test]
    async fn a_host_with_no_session_handle_skips_quietly() {
        let state = SessionState::new();
        state.set_context_window(Some(1000));
        let ctx = state.ctx(&SessionId::from("sess_1"), Path::new("/work"), "compaction");
        replied(&ctx, 999).await;
        let turn = TurnId::from("turn_9");

        let outcome = AutoCompact {
            threshold_percent: 50,
        }
        .call(
            &mut HookEvent::TurnStart {
                turn: &turn,
                messages: &[],
            },
            &ctx,
        )
        .await
        .expect("the hook answers");

        assert_eq!(outcome, HookOutcome::Continue);
    }

    #[test]
    fn the_hooks_sit_at_the_points_they_are_for() {
        assert_eq!(RecordUsage.point(), HookPoint::ModelResponse);
        assert_eq!(
            AutoCompact {
                threshold_percent: 80
            }
            .point(),
            HookPoint::TurnStart
        );
    }

    #[tokio::test]
    async fn a_failed_attempt_is_not_repeated_every_turn_and_backs_off() {
        let rig = rig(Some(8000), Summarizer::Fails("no route".to_owned()));
        replied(&rig.ctx, 7900).await;

        turn_starts(&rig, 80).await;
        assert_eq!(rig.fake.specs.lock().unwrap().len(), 1, "first attempt");

        turn_starts(&rig, 80).await;
        assert_eq!(rig.fake.specs.lock().unwrap().len(), 1, "one turn skipped");

        turn_starts(&rig, 80).await;
        assert_eq!(rig.fake.specs.lock().unwrap().len(), 2, "second attempt");

        for skipped in 1..=2 {
            turn_starts(&rig, 80).await;
            assert_eq!(
                rig.fake.specs.lock().unwrap().len(),
                2,
                "backoff skip {skipped}"
            );
        }
        turn_starts(&rig, 80).await;
        assert_eq!(rig.fake.specs.lock().unwrap().len(), 3, "third attempt");
        assert!(
            rig.warnings
                .lock()
                .unwrap()
                .iter()
                .any(|warning| warning.contains("skipping 1 turn start"))
        );
    }

    #[tokio::test]
    async fn a_later_success_clears_the_failure_and_compacts() {
        let rig = rig(
            Some(8000),
            Summarizer::Failures(
                1,
                "no route".to_owned(),
                Box::new(Summarizer::Answers("the work so far".to_owned())),
            ),
        );
        replied(&rig.ctx, 7900).await;

        turn_starts(&rig, 80).await;
        assert!(!compacted(&rig));
        turn_starts(&rig, 80).await;
        assert!(!compacted(&rig), "the backoff turn skips the retry");
        turn_starts(&rig, 80).await;

        assert!(compacted(&rig));
        let reading = rig
            .ctx
            .with_state(|reading: &mut Reading| (reading.input_tokens, reading.failure.is_some()));
        assert_eq!(reading, (None, false), "success clears the failure state");
    }

    #[tokio::test]
    async fn changing_the_model_or_window_retries_without_waiting_out_backoff() {
        let rig = rig(Some(8000), Summarizer::Fails("no route".to_owned()));
        replied(&rig.ctx, 7900).await;
        rig.state.set_model(Some(ModelRef {
            provider: "alpha".to_owned(),
            model: "one".to_owned(),
        }));

        turn_starts(&rig, 80).await;
        assert_eq!(rig.fake.specs.lock().unwrap().len(), 1);
        rig.state.set_model(Some(ModelRef {
            provider: "beta".to_owned(),
            model: "two".to_owned(),
        }));
        turn_starts(&rig, 80).await;
        assert_eq!(rig.fake.specs.lock().unwrap().len(), 2, "model changed");

        rig.state.set_context_window(Some(9000));
        turn_starts(&rig, 80).await;
        assert_eq!(rig.fake.specs.lock().unwrap().len(), 3, "window changed");
    }

    #[tokio::test]
    async fn a_context_edit_invalidates_the_failed_attempt() {
        let rig = rig(Some(8000), Summarizer::Fails("no route".to_owned()));
        replied(&rig.ctx, 7900).await;
        turn_starts(&rig, 80).await;
        assert_eq!(rig.fake.specs.lock().unwrap().len(), 1);

        rig.fake
            .info
            .lock()
            .unwrap()
            .edits
            .push(ContextEdit::pin(vec!["msg_1".into()]));
        turn_starts(&rig, 80).await;

        assert_eq!(rig.fake.specs.lock().unwrap().len(), 2, "context changed");
    }

    #[tokio::test(start_paused = true)]
    async fn a_stalled_summarizer_times_out_and_is_retried_later() {
        let rig = rig(Some(8000), Summarizer::Pending);
        replied(&rig.ctx, 7900).await;

        turn_starts(&rig, 80).await;
        {
            let warnings = rig.warnings.lock().unwrap();
            assert_eq!(warnings.len(), 1, "{warnings:?}");
            assert!(
                warnings[0].contains("did not finish within 90 seconds"),
                "{warnings:?}"
            );
        }
        assert_eq!(rig.fake.specs.lock().unwrap().len(), 1);
        turn_starts(&rig, 80).await;
        assert_eq!(rig.fake.specs.lock().unwrap().len(), 1, "backoff applies");
    }

    #[tokio::test]
    async fn falling_below_the_threshold_resets_the_failure_cycle() {
        let rig = rig(Some(8000), Summarizer::Fails("no route".to_owned()));
        replied(&rig.ctx, 7900).await;
        turn_starts(&rig, 80).await;
        assert_eq!(rig.fake.specs.lock().unwrap().len(), 1);

        replied(&rig.ctx, 1000).await;
        turn_starts(&rig, 80).await;
        replied(&rig.ctx, 7900).await;
        turn_starts(&rig, 80).await;
        assert_eq!(
            rig.fake.specs.lock().unwrap().len(),
            2,
            "a fresh crossing tries immediately"
        );
    }

    #[test]
    fn bookkeeping_hooks_fail_open() {
        assert_eq!(RecordUsage.fault_policy(), FaultPolicy::FailOpen);
        assert_eq!(
            AutoCompact {
                threshold_percent: 80
            }
            .fault_policy(),
            FaultPolicy::FailOpen
        );
    }
}
