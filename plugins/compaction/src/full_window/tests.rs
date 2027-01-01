use servo_agent_plugin_sdk::{ContextEdit, ContextInfo};

use crate::compact::tests::{answers, compacted, full, ids};
use crate::compact::{Outcome, Trigger};
use crate::fake::{Fake, conversation, entry};
use crate::strategy::Strategy;

/// The messages before the last turn, and one answer over all of them.
#[tokio::test]
async fn everything_before_the_last_turn_is_replaced_by_the_summarizers_answer() {
    let session = Fake::new(conversation(), answers("  the build was fixed \n"));

    let done = compacted(full(&*session, Trigger::Manual).await);

    assert_eq!((done.replaced, done.left, done.failed), (4, 0, 0));
    assert!(!done.folded, "it is what was asked for");
    assert_eq!(done.before, (7000, true));
    assert_eq!(
        done.after,
        7000 - (1900 - "the build was fixed".len() as u64) / 4,
        "the measured size, less the text that went"
    );
    assert_eq!(
        *session.edits.lock().unwrap(),
        [ContextEdit::summarize(
            ids(&["msg_1", "msg_2", "msg_3", "msg_4"]),
            "the build was fixed"
        )],
        "one edit, naming the older messages, never the last turn"
    );
    let asked = session.asked.lock().unwrap();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].purpose, "compaction");
    assert!(asked[0].instructions.contains("summary"));
    assert!(asked[0].instructions.contains("marked outside"));
    let input = &asked[0].input;
    assert!(input.contains("text of msg_1") && input.contains("text of msg_4"));
    assert!(!input.contains("text of msg_5"), "{input}");
}

/// A session `per_message` compacted first has a summary between messages. Each is
/// read where it stands, so the summarizer sees what answered what.
#[tokio::test]
async fn earlier_summaries_are_read_where_they_stand_in_the_conversation() {
    let mut info = conversation();
    info.edits = vec![
        ContextEdit::summarize(ids(&["msg_2"]), "S-first"),
        ContextEdit::summarize(ids(&["msg_4"]), "S-second"),
    ];
    let session = Fake::new(info, answers("all of it"));

    let done = compacted(full(&*session, Trigger::Manual).await);

    let input = session.asked.lock().unwrap()[0].input.clone();
    let at = |text: &str| {
        input
            .find(text)
            .unwrap_or_else(|| panic!("{text}: {input}"))
    };
    assert!(at("text of msg_1") < at("S-first"), "{input}");
    assert!(at("S-first") < at("text of msg_3"), "{input}");
    assert!(at("text of msg_3") < at("S-second"), "{input}");
    assert_eq!(done.replaced, 2, "the two questions are what was new");
    assert_eq!(
        session.edits.lock().unwrap()[0].msg_ids,
        ids(&["msg_1", "msg_2", "msg_3", "msg_4"]),
        "one edit takes both summaries over"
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
        entry("msg_5", "user", 50).with_steered(true),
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

    full(&*session, Trigger::Manual).await.expect("compacts");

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
        full(&*session, Trigger::Manual).await.unwrap(),
        Outcome::Nothing(Strategy::FullWindow)
    );
    assert!(session.asked.lock().unwrap().is_empty());
    assert!(session.edits.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_developer_wake_opens_the_last_turn_like_a_user_message() {
    let mut info = conversation();
    info.entries[4] = entry("msg_5", "developer", 40);
    let session = Fake::new(info, answers("the build was fixed"));

    full(&*session, Trigger::Manual).await.expect("compacts");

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

    let done = compacted(full(&*session, Trigger::Manual).await);

    let edits = session.edits.lock().unwrap().clone();
    assert_eq!(
        edits,
        [ContextEdit::summarize(ids(&["msg_3", "msg_4"]), "summary")],
        "msg_1 is gone and msg_2 is pinned"
    );
    assert_eq!(done.replaced, 2);
}

/// A conversation compacted once: msg_1 to msg_4 are under the summary "S1", and
/// msg_5 and msg_6 have been said since; msg_7 and msg_8 are the last turn.
pub(crate) fn compacted_once() -> ContextInfo {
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

    let done = compacted(full(&*session, Trigger::Manual).await);

    assert_eq!(
        *session.edits.lock().unwrap().last().unwrap(),
        ContextEdit::summarize(
            ids(&["msg_1", "msg_2", "msg_3", "msg_4", "msg_5", "msg_6"]),
            "S2: broken, fixed, then tested"
        ),
        "the old messages ride along so the old summary is superseded"
    );
    let asked = session.asked.lock().unwrap();
    let task = &asked[0].input;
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
    assert_eq!(done.replaced, 2, "only what is new counts as replaced");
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

    let done = compacted(full(&*session, Trigger::Manual).await);

    assert_eq!(
        *session.edits.lock().unwrap(),
        [ContextEdit::summarize(
            ids(&["msg_1", "msg_2"]),
            "the start"
        )]
    );
    let task = session.asked.lock().unwrap()[0].input.clone();
    assert!(task.contains("end of msg_2"), "the second message is read");
    assert!(!task.contains("msg_3"), "the third is not");
    assert_eq!((done.replaced, done.left), (2, 2));
}

#[tokio::test]
async fn an_earlier_summary_counts_against_the_summarizers_window() {
    let mut info = compacted_once();
    info.entries[4] = entry("msg_5", "user", 5_000);
    info.entries[5] = entry("msg_6", "assistant", 5_000);
    info.summarizer_limit = Some(4_096);
    let session = Fake::new(info, answers("S2"));

    full(&*session, Trigger::Manual).await.expect("compacts");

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

    full(&*session, Trigger::Manual).await.expect("compacts");

    assert_eq!(
        *session.edits.lock().unwrap(),
        [ContextEdit::summarize(ids(&["msg_1"]), "the start")]
    );
    let task = session.asked.lock().unwrap()[0].input.clone();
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

    let done = compacted(full(&*session, Trigger::Manual).await);

    assert_eq!((done.replaced, done.left), (4, 0));
    let task = session.asked.lock().unwrap()[0].input.clone();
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
        full(&*session, Trigger::Manual).await.unwrap(),
        Outcome::Nothing(Strategy::FullWindow)
    );
    assert!(session.asked.lock().unwrap().is_empty());
}

/// A message pinned after it was summarized is never taken over, and a message
/// that was dropped is not folded back in.
#[tokio::test]
async fn pinned_and_dropped_messages_are_not_taken_into_the_merge() {
    let mut info = compacted_once();
    info.edits.push(ContextEdit::pin(ids(&["msg_2"])));
    info.edits.push(ContextEdit::drop_messages(ids(&["msg_5"])));
    let session = Fake::new(info, answers("S2"));

    full(&*session, Trigger::Manual).await.expect("compacts");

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
            full(&*session, Trigger::Manual).await.unwrap(),
            Outcome::Nothing(Strategy::FullWindow)
        );
        assert!(session.asked.lock().unwrap().is_empty());
        assert!(session.edits.lock().unwrap().is_empty());
    }

    let mut only_pins = conversation();
    only_pins.edits = vec![ContextEdit::pin(ids(&["msg_1", "msg_2", "msg_3", "msg_4"]))];
    let session = Fake::new(only_pins, answers("summary"));
    assert_eq!(
        full(&*session, Trigger::Manual).await.unwrap(),
        Outcome::Nothing(Strategy::FullWindow)
    );
    assert!(
        session.asked.lock().unwrap().is_empty(),
        "only pins before the last turn"
    );
}
