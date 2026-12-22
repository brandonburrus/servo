use servo_agent_sdk::{ContextEdit, ContextInfo};

use super::fake::{Fake, Summarizer, conversation, entry};
use super::*;

fn answers(text: &str) -> Summarizer {
    Summarizer::Answers(text.to_owned())
}

fn ids(names: &[&str]) -> Vec<MsgId> {
    names.iter().map(|name| (*name).into()).collect()
}

#[tokio::test]
async fn everything_before_the_last_turn_is_replaced_by_the_summarizers_answer() {
    let session = Fake::new(conversation(), answers("  the build was fixed \n"));

    let outcome = compact(&*session, Trigger::Manual).await.expect("compacts");

    assert_eq!(
        outcome,
        Outcome::Compacted {
            replaced: 4,
            left: 0,
            merged: 0,
            removed_bytes: 1900,
            summary_bytes: "the build was fixed".len(),
            tokens_before: Some(7000),
            prompt_cache: false,
        }
    );
    assert_eq!(
        *session.edits.lock().unwrap(),
        [ContextEdit::summarize(
            ids(&["msg_1", "msg_2", "msg_3", "msg_4"]),
            "the build was fixed"
        )],
        "one edit, naming the older messages, never the last turn"
    );
}

/// q1 a1 | q2 a2 q3(steered) a3: the last turn began at `msg_3`, and the message
/// steered into it does not move that.
fn steered_conversation() -> ContextInfo {
    let mut info = conversation();
    info.entries = vec![
        entry("msg_1", "user", 100),
        entry("msg_2", "assistant", 900),
        entry("msg_3", "user", 100),
        entry("msg_4", "assistant", 800),
        ContextEntry {
            steered: true,
            ..entry("msg_5", "user", 50)
        },
        entry("msg_6", "assistant", 60),
    ];
    info
}

/// The turn this keeps verbatim begins at the message that opened it. A message
/// steered in later is part of it, so the request that opened the turn and the
/// work before the steering are not summarized away.
#[tokio::test]
async fn a_message_steered_into_the_last_turn_does_not_start_it() {
    let session = Fake::new(steered_conversation(), answers("the build was fixed"));

    compact(&*session, Trigger::Manual).await.expect("compacts");

    assert_eq!(
        *session.edits.lock().unwrap(),
        [ContextEdit::summarize(
            ids(&["msg_1", "msg_2"]),
            "the build was fixed"
        )],
        "the opening request and what came before the steering stay as they were"
    );
}

#[tokio::test]
async fn a_turn_with_only_steered_messages_after_its_opener_has_nothing_older() {
    let mut info = steered_conversation();
    info.entries.drain(..2);
    let session = Fake::new(info, answers("summary"));

    assert_eq!(
        compact(&*session, Trigger::Manual).await.unwrap(),
        Outcome::Nothing
    );
    assert!(session.specs.lock().unwrap().is_empty());
    assert!(session.edits.lock().unwrap().is_empty());
}

#[tokio::test]
async fn the_summarizer_is_a_toolless_child_on_the_summarizer_role_told_what_to_read() {
    let session = Fake::new(conversation(), answers("summary"));

    compact(&*session, Trigger::Manual).await.expect("compacts");

    let specs = session.specs.lock().unwrap();
    let [spec] = &specs[..] else {
        panic!("one child: {specs:?}");
    };
    assert_eq!(spec.model_role, ModelRole::Summarizer);
    assert_eq!(spec.model, None, "the role picks the model, not the plugin");
    assert_eq!(spec.commands, CommandFilter::Only(Vec::new()));
    assert!(
        spec.system_prompt
            .as_deref()
            .is_some_and(|prompt| prompt.contains("summary"))
    );
    assert!(spec.task.contains("text of msg_1") && spec.task.contains("text of msg_4"));
    assert!(
        !spec.task.contains("text of msg_5"),
        "the last turn is not summarized: {}",
        spec.task
    );
}

#[tokio::test]
async fn a_developer_wake_opens_the_last_turn_like_a_user_message() {
    let mut info = conversation();
    info.entries[4] = entry("msg_5", "developer", 40);
    let session = Fake::new(info, answers("the build was fixed"));

    compact(&*session, Trigger::Manual).await.expect("compacts");

    assert_eq!(
        *session.edits.lock().unwrap(),
        [ContextEdit::summarize(
            ids(&["msg_1", "msg_2", "msg_3", "msg_4"]),
            "the build was fixed"
        )],
        "the last turn opens at the developer wake"
    );
}

#[tokio::test]
async fn pinned_and_already_removed_messages_are_left_alone() {
    let mut info = conversation();
    info.edits = vec![
        ContextEdit::pin(ids(&["msg_2"])),
        ContextEdit::drop_messages(ids(&["msg_1"])),
    ];
    let session = Fake::new(info, answers("summary"));

    let outcome = compact(&*session, Trigger::Manual).await.expect("compacts");

    let edits = session.edits.lock().unwrap().clone();
    assert_eq!(
        edits,
        [ContextEdit::summarize(ids(&["msg_3", "msg_4"]), "summary")],
        "msg_1 is gone and msg_2 is pinned"
    );
    assert!(matches!(outcome, Outcome::Compacted { replaced: 2, .. }));
}

/// A conversation compacted once: msg_1 to msg_4 are under the summary "S1", and
/// msg_5 and msg_6 have been said since; msg_7 and msg_8 are the last turn.
fn compacted_once() -> servo_agent_sdk::ContextInfo {
    let mut info = conversation();
    info.entries = (1..=8)
        .map(|n| {
            entry(
                &format!("msg_{n}"),
                if n % 2 == 1 { "user" } else { "assistant" },
                100,
            )
        })
        .collect();
    info.edits = vec![ContextEdit::summarize(
        ids(&["msg_1", "msg_2", "msg_3", "msg_4"]),
        "S1: the build was broken and is fixed",
    )];
    info
}

/// A second compaction does not leave the first summary behind to be stacked
/// under: the new summary is told the old one, and one edit over the old messages
/// and the new ones takes them all over.
#[tokio::test]
async fn a_second_compaction_folds_the_earlier_summary_into_one() {
    let session = Fake::new(compacted_once(), answers("S2: broken, fixed, then tested"));

    let outcome = compact(&*session, Trigger::Manual).await.expect("compacts");

    assert_eq!(
        *session.edits.lock().unwrap().last().unwrap(),
        ContextEdit::summarize(
            ids(&["msg_1", "msg_2", "msg_3", "msg_4", "msg_5", "msg_6"]),
            "S2: broken, fixed, then tested"
        ),
        "the old messages ride along so the old summary is superseded"
    );
    let specs = session.specs.lock().unwrap();
    let task = &specs[0].task;
    assert!(
        task.contains("[earlier summary]\nS1: the build was broken"),
        "{task}"
    );
    assert!(
        task.contains("text of msg_5") && task.contains("text of msg_6"),
        "{task}"
    );
    assert!(
        !task.contains("text of msg_1"),
        "the messages the old summary stands for are not read again: {task}"
    );
    assert!(matches!(
        outcome,
        Outcome::Compacted {
            replaced: 2,
            merged: 1,
            ..
        }
    ));
    assert!(outcome.describe().contains("earlier summary"));
}

/// q1 to a2, 6,000 bytes each, and a last turn: what the summarizer can be given
/// of the older four depends on its window.
fn four_older_messages(summarizer_limit: u64) -> ContextInfo {
    let mut info = conversation();
    info.entries = vec![
        entry("msg_1", "user", 6_000),
        entry("msg_2", "assistant", 6_000),
        entry("msg_3", "user", 6_000),
        entry("msg_4", "assistant", 6_000),
        entry("msg_5", "user", 50),
        entry("msg_6", "assistant", 60),
    ];
    info.summarizer_limit = Some(summarizer_limit);
    info
}

/// A summarizer with a small window is given the oldest messages that fit half
/// of it, and only those are replaced; the rest wait for the next compaction.
#[tokio::test]
async fn the_summarizer_is_given_only_what_fits_its_window() {
    let session = Fake::new(four_older_messages(8_000), answers("the start"));

    let outcome = compact(&*session, Trigger::Manual).await.expect("compacts");

    assert_eq!(
        *session.edits.lock().unwrap(),
        [ContextEdit::summarize(
            ids(&["msg_1", "msg_2"]),
            "the start"
        )]
    );
    let task = session.specs.lock().unwrap()[0].task.clone();
    assert!(task.contains("end of msg_2"), "the second message is read");
    assert!(!task.contains("msg_3"), "the third is not");
    assert!(
        matches!(
            outcome,
            Outcome::Compacted {
                replaced: 2,
                left: 2,
                removed_bytes: 12_000,
                ..
            }
        ),
        "{outcome:?}"
    );
    assert!(
        outcome
            .describe()
            .contains("2 older messages did not fit the summarizer's window"),
        "{}",
        outcome.describe()
    );
}

#[tokio::test]
async fn an_earlier_summary_counts_against_the_summarizers_window() {
    let mut info = compacted_once();
    info.entries[4] = entry("msg_5", "user", 5_000);
    info.entries[5] = entry("msg_6", "assistant", 5_000);
    info.summarizer_limit = Some(4_096);
    let session = Fake::new(info, answers("S2"));

    compact(&*session, Trigger::Manual).await.expect("compacts");

    assert_eq!(
        *session.edits.lock().unwrap().last().unwrap(),
        ContextEdit::summarize(ids(&["msg_1", "msg_2", "msg_3", "msg_4", "msg_5"]), "S2"),
        "one of the two new messages fits beside the old summary"
    );
}

/// One message larger than the window cannot wait for a later compaction, so its
/// middle is left out, on a character boundary.
#[tokio::test]
async fn a_message_larger_than_the_window_is_cut_in_the_middle() {
    let mut info = four_older_messages(8_000);
    info.entries[0] = entry("msg_1", "user", 40_000);
    let session = Fake::new(info, answers("the start"));

    compact(&*session, Trigger::Manual).await.expect("compacts");

    assert_eq!(
        *session.edits.lock().unwrap(),
        [ContextEdit::summarize(ids(&["msg_1"]), "the start")]
    );
    let task = session.specs.lock().unwrap()[0].task.clone();
    assert!(task.len() <= 16_000 + 40, "{}", task.len());
    assert!(task.contains("[msg_1]"), "the start is kept");
    assert!(task.trim_end().ends_with("end of msg_1"), "the end is kept");
    assert!(task.contains("left out to fit"), "and it says so");
}

/// A window too small to be a real model's would leave the summarizer nothing to
/// read, and what it was not shown would still be replaced.
#[tokio::test]
async fn a_window_too_small_to_be_real_still_gives_the_summarizer_the_messages() {
    let mut info = conversation();
    info.summarizer_limit = Some(2);
    let session = Fake::new(info, answers("the build was fixed"));

    let outcome = compact(&*session, Trigger::Manual).await.expect("compacts");

    assert!(
        matches!(
            outcome,
            Outcome::Compacted {
                replaced: 4,
                left: 0,
                ..
            }
        ),
        "{outcome:?}"
    );
    let task = session.specs.lock().unwrap()[0].task.clone();
    assert!(task.contains("text of msg_1"), "{task}");
    assert!(task.contains("text of msg_4"), "{task}");
}

#[tokio::test]
async fn an_earlier_summary_alone_is_not_compacted_again() {
    let mut info = compacted_once();
    info.entries.truncate(4);
    info.entries.push(entry("msg_5", "user", 100));
    let session = Fake::new(info, answers("summary"));

    assert_eq!(
        compact(&*session, Trigger::Manual).await.unwrap(),
        Outcome::Nothing
    );
    assert!(session.specs.lock().unwrap().is_empty());
}

/// A message pinned after it was summarized is never taken over, and a message
/// that was dropped is not folded back in.
#[tokio::test]
async fn pinned_and_dropped_messages_are_not_taken_into_the_merge() {
    let mut info = compacted_once();
    info.edits.push(ContextEdit::pin(ids(&["msg_2"])));
    info.edits.push(ContextEdit::drop_messages(ids(&["msg_5"])));
    let session = Fake::new(info, answers("S2"));

    compact(&*session, Trigger::Manual).await.expect("compacts");

    let edits = session.edits.lock().unwrap().clone();
    assert_eq!(
        edits.last().unwrap(),
        &ContextEdit::summarize(ids(&["msg_1", "msg_3", "msg_4", "msg_6"]), "S2"),
    );
}

#[tokio::test]
async fn with_nothing_older_than_the_last_turn_nothing_is_asked_or_committed() {
    for entries in [
        vec![entry("msg_1", "user", 10), entry("msg_2", "assistant", 10)],
        Vec::new(),
        vec![entry("msg_1", "assistant", 10)],
    ] {
        let mut info = conversation();
        info.entries = entries;
        let session = Fake::new(info, answers("summary"));

        assert_eq!(
            compact(&*session, Trigger::Manual).await.unwrap(),
            Outcome::Nothing
        );
        assert!(session.specs.lock().unwrap().is_empty());
        assert!(session.edits.lock().unwrap().is_empty());
    }

    let mut only_pins = conversation();
    only_pins.edits = vec![ContextEdit::pin(ids(&["msg_1", "msg_2", "msg_3", "msg_4"]))];
    let session = Fake::new(only_pins, answers("summary"));
    assert_eq!(
        compact(&*session, Trigger::Manual).await.unwrap(),
        Outcome::Nothing
    );
    assert!(
        session.specs.lock().unwrap().is_empty(),
        "only pins before the last turn"
    );
}

#[tokio::test]
async fn a_summarizer_that_fails_or_says_nothing_commits_nothing() {
    let failing = Fake::new(conversation(), Summarizer::Fails("no route".to_owned()));
    let error = compact(&*failing, Trigger::Manual).await.unwrap_err();
    assert!(
        error.contains("summarizer failed") && error.contains("no route"),
        "{error}"
    );
    assert!(failing.edits.lock().unwrap().is_empty());

    let silent = Fake::new(conversation(), answers("  \n"));
    let error = compact(&*silent, Trigger::Manual).await.unwrap_err();
    assert!(error.contains("nothing"), "{error}");
    assert!(silent.edits.lock().unwrap().is_empty());
}

/// A summary that was cut off by the output limit, or by an interrupt, is not
/// the summary of anything: committing it would replace the older context with
/// half a thought.
#[tokio::test]
async fn a_summary_that_did_not_finish_replaces_nothing() {
    for (end, said) in [
        (servo_agent_sdk::ReplyEnd::Truncated, "cut off"),
        (servo_agent_sdk::ReplyEnd::Interrupted, "interrupted"),
    ] {
        let session = Fake::new(
            conversation(),
            Summarizer::EndsEarly("the build was fi".to_owned(), end),
        );

        let error = compact(&*session, Trigger::Manual).await.unwrap_err();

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
            Summarizer::EndsEarly(said.to_owned(), servo_agent_sdk::ReplyEnd::Refused),
        );

        let error = compact(&*session, Trigger::Manual).await.unwrap_err();

        assert!(
            error.contains("refus") && error.contains("content filter"),
            "{said:?}: {error}"
        );
        assert!(session.edits.lock().unwrap().is_empty(), "{said:?}");
    }
}

#[tokio::test]
async fn the_summarizer_is_offered_no_tools_at_all() {
    let session = Fake::new(conversation(), answers("summary"));

    compact(&*session, Trigger::Manual).await.expect("compacts");

    assert!(session.specs.lock().unwrap()[0].no_tools);
}

#[tokio::test]
async fn a_refused_edit_is_a_failure_not_a_success() {
    let mut session = Fake::new(conversation(), answers("summary"));
    Arc::get_mut(&mut session).unwrap().refuses_edit = Some("`msg_9` is not here".to_owned());

    let error = compact(&*session, Trigger::Manual).await.unwrap_err();

    assert!(
        error.contains("could not be applied") && error.contains("msg_9"),
        "{error}"
    );
}

#[test]
fn an_endpoint_with_no_prompt_cache_hears_nothing_about_one() {
    let report = Outcome::Compacted {
        replaced: 4,
        left: 0,
        merged: 0,
        removed_bytes: 4_000,
        summary_bytes: 400,
        tokens_before: Some(7000),
        prompt_cache: false,
    }
    .describe();
    assert!(report.contains("compacted 4 messages"), "{report}");
    assert!(!report.contains("cache"), "{report}");
    assert!(report.ends_with("kept as they were."), "{report}");
}

#[tokio::test]
async fn the_outcome_carries_whether_the_session_speaks_of_a_cache() {
    for held in [true, false] {
        let mut context = conversation();
        context.prompt_cache = held;
        let session = Fake::new(context, answers("a summary"));
        let outcome = compact(&*session, Trigger::Manual).await.expect("compacts");
        assert!(
            matches!(outcome, Outcome::Compacted { prompt_cache, .. } if prompt_cache == held),
            "{outcome:?}"
        );
    }
}

#[test]
fn the_report_says_what_was_replaced_roughly_what_it_saved_and_the_cache_cost() {
    let report = Outcome::Compacted {
        replaced: 4,
        left: 0,
        merged: 0,
        removed_bytes: 4_000,
        summary_bytes: 400,
        tokens_before: Some(7000),
        prompt_cache: true,
    }
    .describe();
    assert!(report.contains("compacted 4 messages"), "{report}");
    assert!(report.contains("roughly 900 tokens"), "{report}");
    assert!(report.contains("7000 tokens"), "{report}");
    assert!(
        report.contains("prompt cache is invalidated from the first replaced message on"),
        "{report}"
    );

    let no_usage = Outcome::Compacted {
        replaced: 1,
        left: 0,
        merged: 0,
        removed_bytes: 10,
        summary_bytes: 50,
        tokens_before: None,
        prompt_cache: false,
    }
    .describe();
    assert!(
        no_usage.contains("roughly 0 tokens"),
        "a summary longer than its source saves none: {no_usage}"
    );
    assert!(!no_usage.contains("last request used"), "{no_usage}");

    assert!(Outcome::Nothing.describe().contains("nothing to compact"));
}

#[tokio::test]
async fn pre_and_post_compaction_fire_with_the_trigger_and_payload() {
    for (trigger, label) in [(Trigger::Manual, "manual"), (Trigger::Auto, "auto")] {
        let session = Fake::new(conversation(), answers("the build was fixed"));

        compact(&*session, trigger).await.expect("compacts");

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

    compact(&*session, Trigger::Manual).await.expect("compacts");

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
            compact(&*session, Trigger::Manual).await.unwrap(),
            Outcome::Nothing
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

    let outcome = compact(&*session, Trigger::Manual).await.expect("answered");

    assert_eq!(
        outcome,
        Outcome::Blocked {
            reason: "freeze window".to_owned()
        }
    );
    assert!(session.specs.lock().unwrap().is_empty());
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
    assert!(compact(&*failing, Trigger::Manual).await.is_err());
    assert_eq!(failing.hook_points(), [HookPoint::PreCompaction]);

    let silent = Fake::new(conversation(), answers("  \n"));
    assert!(compact(&*silent, Trigger::Manual).await.is_err());
    assert_eq!(silent.hook_points(), [HookPoint::PreCompaction]);

    let mut refused = Fake::new(conversation(), answers("summary"));
    Arc::get_mut(&mut refused).unwrap().refuses_edit = Some("`msg_9` is not here".to_owned());
    assert!(compact(&*refused, Trigger::Manual).await.is_err());
    assert_eq!(
        refused.hook_points(),
        [HookPoint::PreCompaction],
        "an edit that did not commit is never a post_compaction"
    );
    assert!(refused.post_edit_counts.lock().unwrap().is_empty());
}

use std::sync::Arc;
