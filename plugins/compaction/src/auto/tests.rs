use std::path::Path;
use std::sync::{Arc, Mutex};

use servo_agent_plugin_sdk::Warning;
use servo_agent_plugin_sdk::host::SessionState;
use servo_agent_plugin_sdk::{
    ContextEdit, FaultPolicy, HookOutcome, HookPhase, HookPoint, ModelRef, NoticeKind,
    PluginConfig, RegisteredHook, SessionHandle, SessionId, SessionView, TurnId, TurnStartAnswer,
    Usage,
};

use super::*;
use crate::fake::{Fake, Summarizer, conversation, entry};
use crate::settings::Settings;
use crate::strategy::Strategy;

/// One session's state, a handle on `fake`, and what its warnings said.
struct Rig {
    state: SessionState,
    ctx: SessionCtx,
    warnings: Arc<Mutex<Vec<String>>>,
    notices: Arc<Mutex<Vec<(NoticeKind, String)>>>,
    fake: Arc<Fake>,
}

fn rig(window: Option<u64>, summarizer: Summarizer) -> Rig {
    rig_with(Fake::new(conversation(), summarizer), window)
}

fn rig_with(fake: Arc<Fake>, window: Option<u64>) -> Rig {
    let state = SessionState::new();
    set_window(&state, window);
    let handle: Arc<dyn SessionHandle> = fake.clone();
    state.set_session_handle(Some(handle));
    let warnings = Arc::new(Mutex::new(Vec::new()));
    let heard = Arc::clone(&warnings);
    state.set_warner(Arc::new(move |plugin: &str, warning: Warning| {
        heard
            .lock()
            .unwrap()
            .push(format!("{plugin}: {}", warning.message));
    }));
    let notices = Arc::new(Mutex::new(Vec::new()));
    let noted = Arc::clone(&notices);
    state.set_noticer(Arc::new(move |kind: NoticeKind, message: &str| {
        noted.lock().unwrap().push((kind, message.to_owned()));
    }));
    let ctx = state.ctx(&SessionId::from("sess_1"), Path::new("/work"), "compaction");
    Rig {
        state,
        ctx,
        warnings,
        notices,
        fake,
    }
}

fn view_of(state: &SessionState) -> SessionView {
    state
        .ctx(&SessionId::from("sess_1"), Path::new("/work"), "compaction")
        .info()
}

fn set_window(state: &SessionState, window: Option<u64>) {
    let mut view = view_of(state);
    view.context_window = window;
    state.set_view(view);
}

fn set_model(state: &SessionState, model: Option<ModelRef>) {
    let mut view = view_of(state);
    view.model = model;
    state.set_view(view);
}

fn replied(state: &SessionState, input_tokens: u64) {
    let mut view = view_of(state);
    if input_tokens > 0 {
        view.last_usage = Some(Usage::new(input_tokens, 1, None, None));
    }
    state.set_view(view);
}

/// The hook at `auto_threshold_percent`, folding everything into one summary: what a
/// compaction replaces is not what these tests are about.
fn hook(auto_threshold_percent: u8) -> AutoCompact {
    AutoCompact {
        settings: Settings {
            auto: true,
            auto_threshold_percent,
            strategy: Strategy::FullWindow,
        },
        auto: Arc::new(AutoSetting::new(true, &PluginConfig::default())),
        activity: Activity::default(),
    }
}

/// `/compact auto off` stops it from the next turn, with no reload, and `on` starts
/// it again.
#[tokio::test]
async fn turned_off_it_does_nothing_and_turned_on_it_acts_on_the_next_turn() {
    let rig = rig(Some(8000), Summarizer::Answers("so far".to_owned()));
    replied(&rig.state, 7900);
    let auto = Arc::new(AutoSetting::new(false, &PluginConfig::default()));
    let hook = AutoCompact {
        auto: Arc::clone(&auto),
        ..hook(80)
    };
    let turn = || TurnStartInput::new(TurnId::from("turn_9"), Vec::new());

    TurnStartHook::call(&hook, turn(), &rig.ctx).await.unwrap();
    assert!(!compacted(&rig));

    auto.wrote(
        servo_agent_plugin_sdk::ConfigScope::User,
        Path::new("/home/me/.servo/config.json"),
        true,
    );
    TurnStartHook::call(&hook, turn(), &rig.ctx).await.unwrap();
    assert!(compacted(&rig));
}

/// The surface is told a compaction is running before the outcome, which takes the
/// place of it.
#[tokio::test]
async fn a_running_compaction_is_shown_until_its_outcome_is() {
    let rig = rig(Some(8000), Summarizer::Answers("so far".to_owned()));
    replied(&rig.state, 7900);
    let told = Arc::new(Mutex::new(Vec::new()));
    let heard = Arc::clone(&told);
    rig.state
        .set_progress(Arc::new(move |kind: NoticeKind, message: &str| {
            heard.lock().unwrap().push((kind, message.to_owned()));
        }));

    turn_starts(&rig, 80).await;

    assert_eq!(
        *told.lock().unwrap(),
        [(
            NoticeKind::Compaction,
            "Compaction is running...".to_owned()
        )]
    );
    assert_eq!(rig.notices.lock().unwrap().len(), 1);
}

async fn turn_starts(rig: &Rig, threshold_percent: u8) -> TurnStartAnswer {
    let turn = TurnId::from("turn_9");
    TurnStartHook::call(
        &hook(threshold_percent),
        TurnStartInput::new(turn, Vec::new()),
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
    replied(&rig.state, 6500);

    let outcome = turn_starts(&rig, 80).await;

    assert_eq!(outcome, TurnStartAnswer::Continue, "the turn runs on");
    assert!(compacted(&rig));
    assert!(rig.warnings.lock().unwrap().is_empty());
    let notices = rig.notices.lock().unwrap();
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert_eq!(notices[0].0, NoticeKind::Compaction);
    assert!(notices[0].1.ends_with("across 4 messages."), "{notices:?}");
}

/// The count a compaction acted on was of a context that is gone, so nothing more
/// happens until a reply measures the new one.
#[tokio::test]
async fn after_a_compaction_nothing_more_happens_until_a_reply_measures_again() {
    let rig = rig(
        Some(8000),
        Summarizer::Answers("the work so far".to_owned()),
    );
    replied(&rig.state, 7900);
    turn_starts(&rig, 80).await;
    assert!(compacted(&rig));
    rig.fake
        .info
        .lock()
        .unwrap()
        .entries
        .push(entry("msg_7", "user", 50));

    turn_starts(&rig, 80).await;
    assert_eq!(
        rig.fake.asked.lock().unwrap().len(),
        1,
        "the same count does not compact twice"
    );

    rig.fake.info.lock().unwrap().measured_edits = 1;
    replied(&rig.state, 6500);
    turn_starts(&rig, 80).await;
    assert_eq!(
        rig.fake.asked.lock().unwrap().len(),
        2,
        "a fresh measurement is acted on"
    );
}

/// The model drops messages itself when it is warned. The count from before that
/// must not start a compaction the model has just made unnecessary.
#[tokio::test]
async fn an_edit_the_model_made_waits_for_the_next_reply_too() {
    let rig = rig(Some(8000), Summarizer::Answers("so far".to_owned()));
    replied(&rig.state, 7900);
    rig.fake
        .info
        .lock()
        .unwrap()
        .edits
        .push(ContextEdit::drop_messages(vec!["msg_2".into()]));

    turn_starts(&rig, 80).await;

    assert!(rig.fake.asked.lock().unwrap().is_empty());
}

/// A compaction that failed changed nothing, so the measured usage still
/// describes the context.
#[tokio::test]
async fn a_failed_compaction_keeps_the_reading() {
    let rig = rig(Some(8000), Summarizer::Fails("no route".to_owned()));
    replied(&rig.state, 7900);

    turn_starts(&rig, 80).await;

    assert_eq!(
        view_of(&rig.state)
            .last_usage
            .map(|usage| usage.input_tokens),
        Some(7900)
    );
    assert!(
        rig.ctx
            .with_state(|reading: &mut Reading| reading.failure.is_some())
    );
}

#[tokio::test]
async fn the_threshold_is_inclusive_and_below_it_nothing_happens() {
    let at = rig(Some(1000), Summarizer::Answers("s".to_owned()));
    replied(&at.state, 800);
    turn_starts(&at, 80).await;
    assert!(compacted(&at), "exactly 80% compacts");

    let below = rig(Some(1000), Summarizer::Answers("s".to_owned()));
    replied(&below.state, 799);
    turn_starts(&below, 80).await;
    assert!(!compacted(&below));
    assert!(below.warnings.lock().unwrap().is_empty());
    assert!(
        below.fake.asked.lock().unwrap().is_empty(),
        "no summarizer was started"
    );
}

#[tokio::test]
async fn a_summarizer_that_fails_changes_nothing_and_never_stops_the_turn() {
    let rig = rig(Some(8000), Summarizer::Fails("no route".to_owned()));
    replied(&rig.state, 7900);

    let outcome = turn_starts(&rig, 80).await;

    assert_eq!(outcome, TurnStartAnswer::Continue);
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

    replied(&rig.state, 0);
    turn_starts(&rig, 80).await;
    assert!(
        !compacted(&rig),
        "a provider that reports zero is not a full context"
    );
}

#[tokio::test]
async fn an_unknown_window_is_warned_about_once_and_never_guessed() {
    let rig = rig(None, Summarizer::Answers("s".to_owned()));
    replied(&rig.state, 7900);

    turn_starts(&rig, 80).await;
    turn_starts(&rig, 80).await;
    turn_starts(&rig, 80).await;

    assert!(!compacted(&rig));
    {
        let warnings = rig.warnings.lock().unwrap();
        assert_eq!(warnings.len(), 1, "once: {warnings:?}");
        assert!(warnings[0].contains("context_window"), "{warnings:?}");
    }

    set_window(&rig.state, Some(8000));
    turn_starts(&rig, 80).await;
    assert!(compacted(&rig), "a window that appears is used");
}

#[tokio::test]
async fn a_host_with_no_session_handle_skips_quietly() {
    let state = SessionState::new();
    set_window(&state, Some(1000));
    let ctx = state.ctx(&SessionId::from("sess_1"), Path::new("/work"), "compaction");
    replied(&state, 999);
    let turn = TurnId::from("turn_9");

    let outcome = TurnStartHook::call(&hook(50), TurnStartInput::new(turn, Vec::new()), &ctx)
        .await
        .expect("the hook answers");

    assert_eq!(outcome, TurnStartAnswer::Continue);
}

#[tokio::test]
async fn auto_compaction_fires_both_hooks_with_the_auto_trigger() {
    let rig = rig(
        Some(8000),
        Summarizer::Answers("the work so far".to_owned()),
    );
    replied(&rig.state, 6500);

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
    replied(&rig.state, 7900);

    let outcome = turn_starts(&rig, 80).await;

    assert_eq!(outcome, TurnStartAnswer::Continue);
    assert!(!compacted(&rig), "no edit was committed");
    assert!(rig.fake.asked.lock().unwrap().is_empty());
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
}

#[test]
fn the_hooks_sit_at_the_points_they_are_for() {
    let compact = RegisteredHook::turn_start("compaction", Arc::new(hook(80)));
    assert_eq!(compact.point(), HookPoint::TurnStart);
    assert_eq!(compact.phase(), HookPhase::Normal);
}

#[tokio::test]
async fn a_failed_attempt_is_not_repeated_every_turn_and_backs_off() {
    let rig = rig(Some(8000), Summarizer::Fails("no route".to_owned()));
    replied(&rig.state, 7900);

    turn_starts(&rig, 80).await;
    assert_eq!(rig.fake.asked.lock().unwrap().len(), 1, "first attempt");

    turn_starts(&rig, 80).await;
    assert_eq!(rig.fake.asked.lock().unwrap().len(), 1, "one turn skipped");

    turn_starts(&rig, 80).await;
    assert_eq!(rig.fake.asked.lock().unwrap().len(), 2, "second attempt");

    for skipped in 1..=2 {
        turn_starts(&rig, 80).await;
        assert_eq!(
            rig.fake.asked.lock().unwrap().len(),
            2,
            "backoff skip {skipped}"
        );
    }
    turn_starts(&rig, 80).await;
    assert_eq!(rig.fake.asked.lock().unwrap().len(), 3, "third attempt");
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
    replied(&rig.state, 7900);

    turn_starts(&rig, 80).await;
    assert!(!compacted(&rig));
    turn_starts(&rig, 80).await;
    assert!(!compacted(&rig), "the backoff turn skips the retry");
    turn_starts(&rig, 80).await;

    assert!(compacted(&rig));
    assert!(
        rig.ctx
            .with_state(|reading: &mut Reading| reading.failure.is_none()),
        "success clears the failure"
    );
}

#[tokio::test]
async fn changing_the_model_or_window_retries_without_waiting_out_backoff() {
    let rig = rig(Some(8000), Summarizer::Fails("no route".to_owned()));
    replied(&rig.state, 7900);
    set_model(&rig.state, Some(ModelRef::new("alpha", "one")));

    turn_starts(&rig, 80).await;
    assert_eq!(rig.fake.asked.lock().unwrap().len(), 1);
    set_model(&rig.state, Some(ModelRef::new("beta", "two")));
    turn_starts(&rig, 80).await;
    assert_eq!(rig.fake.asked.lock().unwrap().len(), 2, "model changed");

    set_window(&rig.state, Some(9000));
    turn_starts(&rig, 80).await;
    assert_eq!(rig.fake.asked.lock().unwrap().len(), 3, "window changed");
}

#[tokio::test]
async fn a_context_edit_invalidates_the_failed_attempt() {
    let rig = rig(Some(8000), Summarizer::Fails("no route".to_owned()));
    replied(&rig.state, 7900);
    turn_starts(&rig, 80).await;
    assert_eq!(rig.fake.asked.lock().unwrap().len(), 1);

    rig.fake
        .info
        .lock()
        .unwrap()
        .edits
        .push(ContextEdit::pin(vec!["msg_1".into()]));
    rig.fake.info.lock().unwrap().measured_edits = 1;
    turn_starts(&rig, 80).await;

    assert_eq!(rig.fake.asked.lock().unwrap().len(), 2, "context changed");
}

#[tokio::test(start_paused = true)]
async fn a_stalled_summarizer_times_out_and_is_retried_later() {
    let rig = rig(Some(8000), Summarizer::Pending);
    replied(&rig.state, 7900);

    turn_starts(&rig, 80).await;
    {
        let warnings = rig.warnings.lock().unwrap();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].contains("did not finish in time"),
            "{warnings:?}"
        );
    }
    assert_eq!(rig.fake.asked.lock().unwrap().len(), 1);
    turn_starts(&rig, 80).await;
    assert_eq!(rig.fake.asked.lock().unwrap().len(), 1, "backoff applies");
}

#[tokio::test]
async fn falling_below_the_threshold_resets_the_failure_cycle() {
    let rig = rig(Some(8000), Summarizer::Fails("no route".to_owned()));
    replied(&rig.state, 7900);
    turn_starts(&rig, 80).await;
    assert_eq!(rig.fake.asked.lock().unwrap().len(), 1);

    replied(&rig.state, 1000);
    turn_starts(&rig, 80).await;
    replied(&rig.state, 7900);
    turn_starts(&rig, 80).await;
    assert_eq!(
        rig.fake.asked.lock().unwrap().len(),
        2,
        "a fresh crossing tries immediately"
    );
}

#[test]
fn bookkeeping_hooks_fail_open() {
    assert_eq!(hook(80).fault_policy(), FaultPolicy::FailOpen);
}
