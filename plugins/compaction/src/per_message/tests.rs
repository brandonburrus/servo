use servo_agent_plugin_sdk::{ContextEdit, ContextInfo, SummarizerRequest};

use super::*;
use crate::compact::Outcome;
use crate::compact::tests::{answers, compacted, ids, messages};
use crate::fake::{Fake, call, conversation, entry, working_conversation};
use crate::strategy::Strategy;

/// The ids of the work found, one list for each stretch.
fn found(info: &ContextInfo) -> Vec<Vec<&str>> {
    let view = View::of(info).expect("a turn");
    stretches(&view)
        .iter()
        .map(|stretch| stretch.work.iter().map(|entry| entry.id.as_str()).collect())
        .collect()
}

/// q1 [w w] a1 | q2 [w] a2 | q3 a3: each run of work becomes one summary, and
/// everything anybody said stays.
#[tokio::test]
async fn each_stretch_of_work_is_replaced_and_what_was_said_stays() {
    let session = Fake::new(working_conversation(), answers("  read the parser\n"));

    let done = compacted(messages(&*session).await);

    assert_eq!((done.replaced, done.failed), (3, 0));
    let summary = format!("{LEAD}read the parser");
    assert_eq!(
        *session.edits.lock().unwrap(),
        [
            ContextEdit::summarize(ids(&["msg_2", "msg_3"]), summary.as_str()),
            ContextEdit::summarize(ids(&["msg_6"]), summary.as_str()),
        ]
    );
}

/// What the summarizer is told around the work, and the work itself.
fn parts(request: &SummarizerRequest) -> (&str, &str) {
    request
        .input
        .split_once("The work to summarize:")
        .expect("two parts")
}

/// The message the work followed is what makes the work make sense, and the reply
/// after it is what the summary stands beside, so both are read, marked as not to
/// be summarized, and neither is replaced.
#[tokio::test]
async fn the_summarizer_reads_the_work_and_the_messages_around_it() {
    let session = Fake::new(working_conversation(), answers("done"));

    messages(&*session).await.expect("compacts");

    let asked = session.asked.lock().unwrap();
    let (context, work) = parts(&asked[0]);
    let (before, after) = context.split_once("The reply").expect("the reply is told");
    assert!(before.contains("for context only") && before.contains("[msg_1]"));
    assert!(after.contains("for context only") && after.contains("[msg_4]"));
    assert!(work.contains("[msg_2]") && work.contains("[msg_3]"));
    assert!(!work.contains("[msg_1]") && !work.contains("[msg_4]"));
    assert!(asked[0].instructions.contains("one stretch"));
    let edits = session.edits.lock().unwrap();
    assert_eq!(edits[0].msg_ids, ids(&["msg_2", "msg_3"]));
}

/// A turn that was steered or cut short has no reply, and one the model is no longer
/// shown is not beside the summary.
#[tokio::test]
async fn work_with_no_reply_beside_it_is_summarized_without_one() {
    let turn = |answer| {
        conversation().with_entries(vec![
            entry("msg_1", "user", 10),
            call("msg_2", 5_000),
            answer,
            entry("msg_4", "user", 10),
        ])
    };
    let dropped = turn(entry("msg_3", "assistant", 10))
        .with_edits(vec![ContextEdit::drop_messages(ids(&["msg_3"]))]);

    for info in [turn(call("msg_3", 5_000)), dropped] {
        let session = Fake::new(info, answers("done"));
        messages(&*session).await.expect("compacts");

        let asked = session.asked.lock().unwrap();
        let (context, _) = parts(&asked[0]);
        assert!(context.contains("[msg_1]"), "{context}");
        assert!(!context.contains("The reply"), "{context}");
    }
}

#[tokio::test]
async fn work_split_by_a_pin_is_read_with_the_reply_on_both_sides() {
    let info = conversation()
        .with_entries(vec![
            entry("msg_1", "user", 10),
            call("msg_2", 5_000),
            call("msg_3", 5_000),
            call("msg_4", 5_000),
            entry("msg_5", "assistant", 10),
            entry("msg_6", "user", 10),
        ])
        .with_edits(vec![ContextEdit::pin(ids(&["msg_3"]))]);
    let session = Fake::new(info, answers("done"));

    messages(&*session).await.expect("compacts");

    let asked = session.asked.lock().unwrap();
    assert_eq!(asked.len(), 2);
    for request in asked.iter() {
        assert!(parts(request).0.contains("[msg_5]"), "{}", request.input);
    }
}

#[test]
fn a_message_steered_in_splits_the_work_and_is_kept() {
    let info = conversation().with_entries(vec![
        entry("msg_1", "user", 10),
        call("msg_2", 5_000),
        entry("msg_3", "user", 10).with_steered(true),
        call("msg_4", 5_000),
        entry("msg_5", "assistant", 10),
        entry("msg_6", "user", 10),
    ]);

    assert_eq!(found(&info), [["msg_2"], ["msg_4"]]);
}

/// What an agent answered is what the model worked with, as a command's output is. The
/// notice before it is Servo's, and stays.
#[test]
fn what_an_agent_answered_is_work() {
    let info = conversation().with_entries(vec![
        entry("msg_1", "user", 10),
        call("msg_2", 5_000),
        entry("msg_3", "developer", 10).with_steered(true),
        entry("msg_4", "report", 5_000),
        call("msg_5", 5_000),
        entry("msg_6", "assistant", 10),
        entry("msg_7", "developer", 10),
        entry("msg_8", "report", 5_000),
        entry("msg_9", "assistant", 10),
    ]);

    assert_eq!(found(&info), [vec!["msg_2"], vec!["msg_4", "msg_5"]]);
}

#[test]
fn a_developer_wake_splits_the_work_like_a_message() {
    let info = conversation().with_entries(vec![
        entry("msg_1", "user", 10),
        call("msg_2", 5_000),
        entry("msg_3", "assistant", 10),
        entry("msg_4", "developer", 10),
        call("msg_5", 5_000),
        entry("msg_6", "assistant", 10),
        entry("msg_7", "user", 10),
    ]);

    assert_eq!(found(&info), [["msg_2"], ["msg_5"]]);
}

/// It is kept as it came, between the lines that say whose words it is not.
#[test]
fn text_from_elsewhere_splits_the_work_like_a_message() {
    let info = conversation().with_entries(vec![
        entry("msg_1", "outside", 5_000),
        call("msg_2", 5_000),
        entry("msg_3", "assistant", 10),
        entry("msg_4", "outside", 5_000),
        call("msg_5", 5_000),
        entry("msg_6", "assistant", 10),
        entry("msg_7", "user", 10),
    ]);

    assert_eq!(found(&info), [["msg_2"], ["msg_5"]]);
}

/// A turn that was interrupted ended on a call. There is no answer to keep, so all
/// of it is work.
#[test]
fn a_turn_that_ended_on_a_call_is_all_work() {
    let info = conversation().with_entries(vec![
        entry("msg_1", "user", 10),
        call("msg_2", 3_000),
        call("msg_3", 3_000),
        entry("msg_4", "user", 10),
    ]);

    assert_eq!(found(&info), [["msg_2", "msg_3"]]);
}

#[test]
fn pinned_and_already_replaced_work_is_left_alone() {
    let mut info = working_conversation();
    info.edits = vec![
        ContextEdit::pin(ids(&["msg_3"])),
        ContextEdit::summarize(ids(&["msg_6"]), "done before"),
    ];

    assert_eq!(found(&info), [["msg_2"]]);
}

/// One summary over both sides would be shown before what stays between them.
#[test]
fn work_on_both_sides_of_something_that_stays_is_summarized_apart() {
    let around = |edits| {
        conversation()
            .with_entries(vec![
                entry("msg_1", "user", 10),
                call("msg_2", 5_000),
                call("msg_3", 5_000),
                call("msg_4", 5_000),
                entry("msg_5", "assistant", 10),
                entry("msg_6", "user", 10),
            ])
            .with_edits(edits)
    };

    for stays in [
        ContextEdit::pin(ids(&["msg_3"])),
        ContextEdit::summarize(ids(&["msg_3"]), "done before"),
    ] {
        assert_eq!(found(&around(vec![stays])), [["msg_2"], ["msg_4"]]);
    }
    assert_eq!(
        found(&around(vec![ContextEdit::drop_messages(ids(&["msg_3"]))])),
        [["msg_2", "msg_4"]],
        "nothing is shown where a dropped message was"
    );
}

#[test]
fn work_too_small_to_be_worth_a_request_is_left_as_it_is() {
    let turn = |bytes| {
        conversation().with_entries(vec![
            entry("msg_1", "user", 10),
            call("msg_2", bytes),
            entry("msg_3", "assistant", 10),
            entry("msg_4", "user", 10),
        ])
    };

    assert!(found(&turn(MIN_WORK_BYTES - 1)).is_empty());
    assert_eq!(found(&turn(MIN_WORK_BYTES)), [["msg_2"]]);
}

#[tokio::test]
async fn a_conversation_with_no_work_in_it_has_nothing_to_summarize() {
    let session = Fake::new(conversation(), answers("done"));

    assert_eq!(
        messages(&*session).await.unwrap(),
        Outcome::Nothing(Strategy::PerMessage)
    );
    assert!(session.asked.lock().unwrap().is_empty());
    assert!(session.hooks.lock().unwrap().is_empty());
}

/// Once summarized, work is not read or paid for again: only what is new since is.
#[tokio::test]
async fn a_second_compaction_only_covers_new_work() {
    let session = Fake::new(working_conversation(), answers("done"));
    messages(&*session).await.expect("compacts");
    {
        let mut info = session.info.lock().unwrap();
        info.entries.push(call("msg_10", 5_000));
        info.entries.push(entry("msg_11", "user", 10));
    }

    messages(&*session).await.expect("compacts again");

    let edits = session.edits.lock().unwrap();
    assert_eq!(edits.len(), 3);
    assert_eq!(edits[2].msg_ids, ids(&["msg_9", "msg_10"]));
}

#[tokio::test]
async fn a_summary_no_shorter_than_the_work_is_not_used() {
    let session = Fake::new(working_conversation(), answers(&"x".repeat(40_000)));

    let error = messages(&*session).await.unwrap_err();

    assert!(error.contains("no shorter"), "{error}");
    assert!(session.edits.lock().unwrap().is_empty());
}

#[tokio::test]
async fn work_larger_than_the_summarizers_window_is_cut_in_the_middle() {
    let mut info = working_conversation();
    info.summarizer_limit = Some(4_096);
    let session = Fake::new(info, answers("done"));

    messages(&*session).await.expect("compacts");

    for asked in session.asked.lock().unwrap().iter() {
        assert!(asked.input.len() <= 8_192, "{}", asked.input.len());
        assert!(asked.input.contains("left out to fit"));
        assert!(asked.input.starts_with("The message the work followed"));
    }
}

/// The messages around the work are held to their own share, so long ones leave room
/// for it and cutting the work never takes them or a heading with it.
#[tokio::test]
async fn long_messages_around_the_work_leave_room_for_it() {
    let info = conversation()
        .with_entries(vec![
            entry("msg_1", "user", 30_000),
            call("msg_2", 30_000),
            entry("msg_3", "assistant", 30_000),
            entry("msg_4", "user", 10),
        ])
        .with_summarizer_limit(Some(4_096));
    let session = Fake::new(info, answers("done"));

    messages(&*session).await.expect("compacts");

    let asked = session.asked.lock().unwrap();
    let input = &asked[0].input;
    assert!(input.len() <= 8_192, "{}", input.len());
    let (context, work) = parts(&asked[0]);
    assert!(work.len() > 8_192 / 3, "{}", work.len());
    for (part, id) in [(context, "msg_1"), (context, "msg_3"), (work, "msg_2")] {
        assert!(part.contains(&format!("[{id}]")), "{input}");
        assert!(part.contains(&format!("end of {id}")), "{input}");
    }
}
