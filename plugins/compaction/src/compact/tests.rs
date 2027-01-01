use std::sync::Arc;

use servo_agent_plugin_sdk::ContextInfo;

use super::*;
use crate::fake::{Fake, Summarizer, call, conversation, entry, working_conversation};
use crate::full_window::tests::compacted_once;

pub(crate) fn answers(text: &str) -> Summarizer {
    Summarizer::Answers(text.to_owned())
}

pub(crate) fn ids(names: &[&str]) -> Vec<MsgId> {
    names.iter().map(|name| (*name).into()).collect()
}

async fn named(
    session: &dyn SessionOps,
    trigger: Trigger,
    strategy: Strategy,
) -> Result<Outcome, String> {
    compact(session, run(trigger, Choice::Named(strategy), &|| {})).await
}

/// A run nothing gives up on, telling `started` when it begins.
pub(crate) fn run(trigger: Trigger, choice: Choice, started: &(dyn Fn() + Send + Sync)) -> Run<'_> {
    static ACTIVITY: std::sync::LazyLock<Activity> = std::sync::LazyLock::new(Activity::default);
    Run {
        trigger,
        choice,
        deadline: None,
        activity: &ACTIVITY,
        started,
        finished: &|_| {},
    }
}

/// Compact with `full_window`, by name.
pub(crate) async fn full(session: &dyn SessionOps, trigger: Trigger) -> Result<Outcome, String> {
    named(session, trigger, Strategy::FullWindow).await
}

/// Compact with `per_message`, by name.
pub(crate) async fn messages(session: &dyn SessionOps) -> Result<Outcome, String> {
    named(session, Trigger::Manual, Strategy::PerMessage).await
}

pub(crate) fn compacted(outcome: Result<Outcome, String>) -> Compacted {
    match outcome.expect("compacts") {
        Outcome::Compacted(done) => done,
        other => panic!("not a compaction: {other:?}"),
    }
}

/// A summarizer that behaves as `first` for the first stretch of
/// [`working_conversation`], and answers any other.
fn first_stretch(first: Summarizer) -> Summarizer {
    Summarizer::By(Arc::new(move |input| {
        if input.contains("[msg_2]") {
            first.clone()
        } else {
            answers("tests pass now")
        }
    }))
}

fn done() -> Compacted {
    Compacted {
        replaced: 25,
        before: (101_009, true),
        after: 46_956,
        ..Compacted::default()
    }
}

#[test]
fn the_report_gives_the_size_before_and_after_and_how_many_messages() {
    assert_eq!(
        Outcome::Compacted(done()).describe(),
        "Compaction complete, compacted 101,009 tokens down to ~46,956 tokens across 25 messages."
    );
    let small = Compacted {
        replaced: 1,
        before: (999, false),
        after: 7,
        ..Compacted::default()
    };
    assert_eq!(
        Outcome::Compacted(small).describe(),
        "Compaction complete, compacted ~999 tokens down to ~7 tokens across 1 message.",
        "a size nobody measured says so"
    );
}

#[test]
fn the_report_adds_a_sentence_only_for_what_the_person_would_not_expect() {
    let folded = Compacted {
        folded: true,
        ..done()
    };
    let failed = |failed| Compacted { failed, ..done() }.describe();
    let left = |left| Compacted { left, ..done() }.describe();
    for (said, ending) in [
        (
            folded.describe(),
            "Your earlier messages were folded into the summary to make enough room.",
        ),
        (
            failed(1),
            "1 stretch of work could not be summarized and stays as before.",
        ),
        (
            failed(3),
            "3 stretches of work could not be summarized and stay as before.",
        ),
        (left(1), "compact again to summarize it."),
        (left(2), "compact again to summarize them."),
    ] {
        assert!(said.ends_with(ending), "{said}");
    }
}

#[test]
fn nothing_to_do_says_why_and_what_else_could_be_done() {
    let work = Outcome::Nothing(Strategy::PerMessage).describe();
    assert!(
        work.starts_with("nothing to compact") && work.contains("/compact full"),
        "{work}"
    );
    let all = Outcome::Nothing(Strategy::FullWindow).describe();
    assert!(
        all.starts_with("nothing to compact") && !all.contains("/compact"),
        "{all}"
    );
}

/// The count a report opens with is the last request's while it still describes the
/// context, and an estimate once an edit has changed what it counted.
#[tokio::test]
async fn a_stale_count_is_replaced_by_an_estimate() {
    let mut info = conversation();
    info.edits = vec![ContextEdit::pin(ids(&["msg_6"]))];
    let session = Fake::new(info, answers("short"));

    let done = compacted(full(&*session, Trigger::Manual).await);

    assert_eq!(
        done.before,
        (servo_agent_plugin_sdk::estimate_tokens(2_010), false)
    );
}

#[tokio::test]
async fn a_summarizer_that_fails_or_says_nothing_commits_nothing() {
    let failing = Fake::new(conversation(), Summarizer::Fails("no route".to_owned()));
    let error = full(&*failing, Trigger::Manual).await.unwrap_err();
    assert!(
        error.contains("summarizer failed") && error.contains("no route"),
        "{error}"
    );
    assert!(failing.edits.lock().unwrap().is_empty());

    let silent = Fake::new(conversation(), answers("  \n"));
    let error = full(&*silent, Trigger::Manual).await.unwrap_err();
    assert!(error.contains("nothing"), "{error}");
    assert!(silent.edits.lock().unwrap().is_empty());
}

/// A summary that was cut off by the output limit, or by an interrupt, is not
/// the summary of anything: committing it would replace the older context with
/// half a thought.
#[tokio::test]
async fn a_summary_that_did_not_finish_replaces_nothing() {
    for (end, said) in [
        (servo_agent_plugin_sdk::ReplyEnd::Truncated, "cut off"),
        (servo_agent_plugin_sdk::ReplyEnd::Interrupted, "interrupted"),
    ] {
        let session = Fake::new(
            conversation(),
            Summarizer::EndsEarly("the build was fi".to_owned(), end),
        );

        let error = full(&*session, Trigger::Manual).await.unwrap_err();

        assert!(error.contains(said), "{end:?}: {error}");
        assert!(session.edits.lock().unwrap().is_empty(), "{end:?}");
    }
}

/// A refusal is ordinary reply text, so without its own ending it would be
/// committed as the summary and the model would never see the history again.
#[tokio::test]
async fn a_summarizer_that_refused_or_was_filtered_replaces_nothing() {
    for said in ["I can't help with that", ""] {
        let session = Fake::new(
            conversation(),
            Summarizer::EndsEarly(said.to_owned(), servo_agent_plugin_sdk::ReplyEnd::Refused),
        );

        let error = full(&*session, Trigger::Manual).await.unwrap_err();

        assert!(
            error.contains("refus") && error.contains("content filter"),
            "{said:?}: {error}"
        );
        assert!(session.edits.lock().unwrap().is_empty(), "{said:?}");
    }
}

#[tokio::test]
async fn a_refused_edit_is_a_failure_not_a_success() {
    let mut session = Fake::new(conversation(), answers("summary"));
    Arc::get_mut(&mut session).unwrap().refuses_edit = Some("`msg_9` is not here".to_owned());

    let error = full(&*session, Trigger::Manual).await.unwrap_err();

    assert!(
        error.contains("could not be applied") && error.contains("msg_9"),
        "{error}"
    );
}

#[tokio::test]
async fn pre_and_post_compaction_fire_with_the_trigger_and_payload() {
    for (trigger, label) in [(Trigger::Manual, "manual"), (Trigger::Auto, "auto")] {
        let session = Fake::new(conversation(), answers("the build was fixed"));

        full(&*session, trigger).await.expect("compacts");

        let hooks = session.hooks.lock().unwrap().clone();
        assert_eq!(
            session.hook_points(),
            [HookPoint::PreCompaction, HookPoint::PostCompaction],
            "{label}"
        );
        assert_eq!(hooks[0].trigger.as_deref(), Some(label));
        assert_eq!(hooks[0].tokens_before, Some(7000));
        assert_eq!(hooks[1].trigger.as_deref(), Some(label));
        assert_eq!(hooks[1].replaced, Some(4));
        assert_eq!(hooks[1].merged, Some(0));
        assert_eq!(hooks[1].removed_bytes, Some(1900));
        assert_eq!(
            hooks[1].summary_bytes,
            Some("the build was fixed".len() as u64)
        );
        assert_eq!(hooks[1].tokens_before, Some(7000));
        assert_eq!(hooks[1].prompt_cache, Some(false));
        assert_eq!(
            *session.post_edit_counts.lock().unwrap(),
            [1],
            "{label}: post fires only after the edit committed"
        );
    }
}

#[tokio::test]
async fn post_compaction_payload_carries_merged_prior_summaries_and_cache_flag() {
    let mut info = compacted_once();
    info.prompt_cache = true;
    info.last_input_tokens = None;
    let session = Fake::new(info, answers("S2"));

    full(&*session, Trigger::Manual).await.expect("compacts");

    let hooks = session.hooks.lock().unwrap().clone();
    let post = &hooks[1];
    assert_eq!(post.point, HookPoint::PostCompaction);
    assert_eq!(post.merged, Some(1));
    assert_eq!(post.tokens_before, None);
    assert_eq!(post.prompt_cache, Some(true));
    assert_eq!(post.replaced, Some(2));
}

#[tokio::test]
async fn nothing_to_compact_fires_no_hooks() {
    let mut only_pins = conversation();
    only_pins.edits = vec![ContextEdit::pin(ids(&["msg_1", "msg_2", "msg_3", "msg_4"]))];
    for info in [only_pins, ContextInfo::default()] {
        let session = Fake::new(info, answers("summary"));

        assert_eq!(
            full(&*session, Trigger::Manual).await.unwrap(),
            Outcome::Nothing(Strategy::FullWindow)
        );
        assert!(session.hooks.lock().unwrap().is_empty());
    }
}

#[tokio::test]
async fn a_blocked_pre_compaction_reads_or_commits_nothing_and_fires_no_post() {
    let mut session = Fake::new(conversation(), answers("summary"));
    Arc::get_mut(&mut session).unwrap().pre_verdict = HookOutcome::Block {
        reason: "freeze window".to_owned(),
    };

    let outcome = full(&*session, Trigger::Manual).await.expect("answered");

    assert_eq!(
        outcome,
        Outcome::Blocked {
            reason: "freeze window".to_owned()
        }
    );
    assert!(session.asked.lock().unwrap().is_empty());
    assert!(session.edits.lock().unwrap().is_empty());
    assert_eq!(session.hook_points(), [HookPoint::PreCompaction]);
    assert!(session.post_edit_counts.lock().unwrap().is_empty());

    let report = outcome.describe();
    assert!(report.contains("freeze window"), "{report}");
    assert!(!report.contains("failed"), "{report}");
}

#[tokio::test]
async fn failures_fire_pre_compaction_but_never_post() {
    let failing = Fake::new(conversation(), Summarizer::Fails("no route".to_owned()));
    assert!(full(&*failing, Trigger::Manual).await.is_err());
    assert_eq!(failing.hook_points(), [HookPoint::PreCompaction]);

    let silent = Fake::new(conversation(), answers("  \n"));
    assert!(full(&*silent, Trigger::Manual).await.is_err());
    assert_eq!(silent.hook_points(), [HookPoint::PreCompaction]);

    let mut refused = Fake::new(conversation(), answers("summary"));
    Arc::get_mut(&mut refused).unwrap().refuses_edit = Some("`msg_9` is not here".to_owned());
    assert!(full(&*refused, Trigger::Manual).await.is_err());
    assert_eq!(
        refused.hook_points(),
        [HookPoint::PreCompaction],
        "an edit that did not commit is never a post_compaction"
    );
    assert!(refused.post_edit_counts.lock().unwrap().is_empty());
}

/// One failed stretch does not lose the others, and the report says so.
#[tokio::test]
async fn the_summaries_that_arrived_are_kept_when_one_does_not() {
    let session = Fake::new(
        working_conversation(),
        first_stretch(Summarizer::Fails("no route".to_owned())),
    );

    let done = compacted(messages(&*session).await);

    assert_eq!((done.replaced, done.failed), (1, 1));
    let edits = session.edits.lock().unwrap();
    assert_eq!(edits.len(), 1);
    assert_eq!(edits[0].msg_ids, ids(&["msg_6"]));
}

#[tokio::test]
async fn when_no_stretch_can_be_summarized_nothing_changes_and_the_reason_is_given() {
    let session = Fake::new(
        working_conversation(),
        Summarizer::Fails("no route".to_owned()),
    );

    let error = messages(&*session).await.unwrap_err();

    assert!(error.contains("no route"), "{error}");
    assert!(session.edits.lock().unwrap().is_empty());
    assert_eq!(session.hook_points(), [HookPoint::PreCompaction]);
}

/// What arrived before the deadline is used: a summary paid for is not thrown away
/// because another one stalled.
#[tokio::test(start_paused = true)]
async fn a_deadline_keeps_what_arrived_and_gives_up_on_the_rest() {
    let session = Fake::new(working_conversation(), first_stretch(Summarizer::Pending));
    let run = Run {
        deadline: Some(Instant::now() + std::time::Duration::from_secs(90)),
        ..run(Trigger::Auto, Choice::Named(Strategy::PerMessage), &|| {})
    };

    let done = compacted(compact(&*session, run).await);

    assert_eq!((done.replaced, done.failed), (1, 1));
}

/// Many stretches, asked for a few at a time, and committed in the order the
/// conversation has them.
#[tokio::test(start_paused = true)]
async fn at_most_four_are_asked_for_at_once_and_all_are_committed_in_order() {
    let mut info = conversation();
    info.entries = (0..10)
        .flat_map(|turn| {
            [
                entry(&format!("ask_{turn}"), "user", 10),
                call(&format!("work_{turn}"), 5_000),
                entry(&format!("said_{turn}"), "assistant", 10),
            ]
        })
        .collect();
    let session = Fake::new(info, Summarizer::Slowly("done".to_owned()));

    let done = compacted(messages(&*session).await);

    assert_eq!(done.replaced, 9, "every turn but the last");
    assert_eq!(session.out.lock().unwrap().1, AT_ONCE);
    let edits = session.edits.lock().unwrap();
    let named: Vec<&str> = edits.iter().map(|edit| edit.msg_ids[0].as_str()).collect();
    let expected: Vec<String> = (0..9).map(|turn| format!("work_{turn}")).collect();
    assert_eq!(named, expected);
}

/// Dropped while it waits, as Esc does: the answers already in are not applied, so
/// "nothing was changed" is true.
#[tokio::test(start_paused = true)]
async fn dropping_a_compaction_that_waits_commits_nothing() {
    let session = Fake::new(working_conversation(), first_stretch(Summarizer::Pending));

    let waited = tokio::time::timeout(std::time::Duration::from_secs(5), messages(&*session)).await;

    assert!(waited.is_err());
    assert_eq!(
        session.asked.lock().unwrap().len(),
        2,
        "both were asked for"
    );
    assert!(session.edits.lock().unwrap().is_empty());
}

/// The person is told a compaction is running only once one is: not when there is
/// nothing to do, and not when a hook refused it.
#[tokio::test]
async fn a_run_says_it_started_only_when_it_will_ask_for_a_summary() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let full = Choice::Named(Strategy::FullWindow);
    let told = AtomicUsize::new(0);
    let started = || {
        told.fetch_add(1, Ordering::Relaxed);
    };

    let empty = Fake::new(ContextInfo::default(), answers("x"));
    let done = compact(&*empty, run(Trigger::Manual, full, &started)).await;
    assert_eq!(done, Ok(Outcome::Nothing(Strategy::FullWindow)));
    let mut blocked = Fake::new(conversation(), answers("x"));
    Arc::get_mut(&mut blocked).unwrap().pre_verdict = HookOutcome::Block {
        reason: "freeze window".to_owned(),
    };
    let done = compact(&*blocked, run(Trigger::Manual, full, &started)).await;
    assert!(matches!(done, Ok(Outcome::Blocked { .. })), "{done:?}");
    assert_eq!(told.load(Ordering::Relaxed), 0);

    let session = Fake::new(conversation(), answers("x"));
    compacted(compact(&*session, run(Trigger::Manual, full, &started)).await);
    assert_eq!(told.load(Ordering::Relaxed), 1);
}

/// One stretch that stalls holds back none of the others: each is asked for as soon
/// as there is room, and the ones that were answered are committed in order.
#[tokio::test(start_paused = true)]
async fn a_stalled_request_does_not_keep_later_ones_from_being_asked() {
    let mut info = conversation();
    info.entries = (0..9)
        .flat_map(|turn| {
            [
                entry(&format!("ask_{turn}"), "user", 10),
                call(&format!("work_{turn}"), 5_000),
                entry(&format!("said_{turn}"), "assistant", 10),
            ]
        })
        .collect();
    let session = Fake::new(
        info,
        Summarizer::By(Arc::new(|input| {
            if input.contains("work_0") {
                Summarizer::Pending
            } else {
                Summarizer::Slowly("done".to_owned())
            }
        })),
    );
    let run = Run {
        deadline: Some(Instant::now() + std::time::Duration::from_secs(90)),
        ..run(Trigger::Auto, Choice::Named(Strategy::PerMessage), &|| {})
    };

    let done = compacted(compact(&*session, run).await);

    assert_eq!((done.replaced, done.failed), (7, 1));
    let edits = session.edits.lock().unwrap();
    let named: Vec<&str> = edits.iter().map(|edit| edit.msg_ids[0].as_str()).collect();
    let expected: Vec<String> = (1..8).map(|turn| format!("work_{turn}")).collect();
    assert_eq!(named, expected);
}

/// The hook is told of something done, so one that never ends costs the wait and not
/// the outcome, which was reported before it was asked.
#[tokio::test(start_paused = true)]
async fn a_post_compaction_hook_that_stalls_is_given_up_on() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let mut session = Fake::new(conversation(), answers("short"));
    Arc::get_mut(&mut session).unwrap().post_stalls = true;
    let reported = AtomicUsize::new(0);
    let finished = |done: &Compacted| {
        reported.store(done.replaced, Ordering::Relaxed);
    };
    let begun = Instant::now();
    let run = Run {
        deadline: Some(begun + std::time::Duration::from_secs(90)),
        finished: &finished,
        ..run(Trigger::Auto, Choice::Named(Strategy::FullWindow), &|| {})
    };

    let done = compacted(compact(&*session, run).await);

    assert_eq!(done.replaced, 4);
    assert_eq!(reported.load(Ordering::Relaxed), 4);
    assert!(begun.elapsed() < std::time::Duration::from_secs(120));
}

/// A handler that is slow before anything is read costs the attempt, and not the hook,
/// which the host would turn off for the session once its own limit was up.
#[tokio::test(start_paused = true)]
async fn a_pre_compaction_hook_that_stalls_fails_the_attempt_in_time() {
    let mut session = Fake::new(conversation(), answers("short"));
    Arc::get_mut(&mut session).unwrap().pre_stalls = true;
    let begun = Instant::now();
    let run = Run {
        deadline: Some(begun + std::time::Duration::from_secs(90)),
        ..run(Trigger::Auto, Choice::Named(Strategy::FullWindow), &|| {})
    };

    let failed = compact(&*session, run).await;

    assert!(failed.is_err_and(|why| why.contains("did not finish in time")));
    assert!(session.asked.lock().unwrap().is_empty());
    assert!(begun.elapsed() < std::time::Duration::from_secs(120));
}
