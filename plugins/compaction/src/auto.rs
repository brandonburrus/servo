//! Compacting on its own: remember each reply's size, and at the start of a turn
//! compact when the last request came within the threshold of the window.

use async_trait::async_trait;
use servo_agent_sdk::{Hook, HookEvent, HookOutcome, HookPoint, Result, SessionCtx};

use crate::compact::{Outcome, Trigger, compact};

/// What the plugin keeps for a session.
#[derive(Debug, Default)]
struct Reading {
    /// The input tokens the last reply reported for its request.
    input_tokens: Option<u64>,
    /// Whether the person was already told the model's window is unknown.
    warned_unknown_window: bool,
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
            return Ok(HookOutcome::Continue);
        }
        let Some(session) = ctx.session() else {
            return Ok(HookOutcome::Continue);
        };
        match compact(&*session, Trigger::Auto).await {
            Ok(Outcome::Nothing) => {}
            // A hook declined before anything was read or committed: the context
            // is exactly as it was, so the reading still describes it.
            Ok(Outcome::Blocked { .. }) => {}
            Ok(compacted) => {
                // The count described the context before it was replaced; the next
                // reply measures the new one.
                ctx.with_state(|reading: &mut Reading| reading.input_tokens = None);
                ctx.warn(&compacted.describe());
            }
            Err(reason) => ctx.warn(&format!(
                "automatic compaction failed and changed nothing: {reason}"
            )),
        }
        Ok(HookOutcome::Continue)
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::{Arc, Mutex};

    use servo_agent_sdk::{
        FinishReason, ModelReply, SessionHandle, SessionId, SessionState, TurnId, Usage,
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
        rig_with(Fake::new(conversation(), summarizer), window)
    }

    fn rig_with(fake: Arc<Fake>, window: Option<u64>) -> Rig {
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
                reasoning_tokens: None,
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

    #[tokio::test]
    async fn auto_compaction_fires_both_hooks_with_the_auto_trigger() {
        let rig = rig(
            Some(8000),
            Summarizer::Answers("the work so far".to_owned()),
        );
        replied(&rig.ctx, 6500).await;

        turn_starts(&rig, 80).await;

        let hooks = rig.fake.hooks.lock().unwrap().clone();
        let points: Vec<_> = hooks.iter().map(|payload| payload.point).collect();
        assert_eq!(
            points,
            [HookPoint::PreCompaction, HookPoint::PostCompaction]
        );
        assert_eq!(hooks[0].trigger.as_deref(), Some("auto"));
        assert_eq!(hooks[0].tokens_before, Some(7000));
        assert_eq!(hooks[1].trigger.as_deref(), Some("auto"));
        assert_eq!(hooks[1].replaced, Some(4));
    }

    #[tokio::test]
    async fn a_blocked_pre_compaction_is_skipped_silently_and_leaves_the_context_alone() {
        let mut fake = Fake::new(
            conversation(),
            Summarizer::Answers("the work so far".to_owned()),
        );
        Arc::get_mut(&mut fake).unwrap().pre_verdict = HookOutcome::Block {
            reason: "freeze window".to_owned(),
        };
        let rig = rig_with(fake, Some(8000));
        replied(&rig.ctx, 7900).await;

        let outcome = turn_starts(&rig, 80).await;

        assert_eq!(outcome, HookOutcome::Continue);
        assert!(!compacted(&rig), "no edit was committed");
        assert!(rig.fake.specs.lock().unwrap().is_empty());
        assert!(
            rig.warnings.lock().unwrap().is_empty(),
            "auto compaction skips silently: {:?}",
            rig.warnings.lock().unwrap()
        );
        assert_eq!(
            rig.fake.hook_points(),
            [HookPoint::PreCompaction],
            "no post_compaction after a block"
        );
        assert_eq!(
            rig.ctx
                .with_state(|reading: &mut Reading| reading.input_tokens),
            Some(7900),
            "the reading still describes the unchanged context"
        );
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
}
