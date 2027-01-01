use servo_agent_plugin_sdk::ContextInfo;

use super::*;
use crate::compact::tests::{answers, compacted, run};
use crate::compact::{Outcome, Run, Trigger, compact};
use crate::fake::{Fake, call, conversation, entry, working_conversation};
use crate::per_message::{Stretch, stretches};

const DEFAULT: Choice = Choice::Configured {
    strategy: Strategy::PerMessage,
    threshold_percent: 90,
};

/// What `choice` comes to on `info`, with the work `per_message` would find.
fn settled(info: &ContextInfo, choice: Choice) -> Strategy {
    let view = View::of(info).expect("a turn");
    let work = stretches(&view).iter().map(Stretch::bytes).sum();
    choice.settle(&view, work)
}

/// `said` bytes of conversation, `work` bytes of work, and a last turn of `last`
/// bytes, filling `used` of a 1000 token window.
fn filled(said: usize, work: usize, last: usize, used: u64) -> ContextInfo {
    conversation()
        .with_entries(vec![
            entry("msg_1", "user", said),
            call("msg_2", work),
            entry("msg_3", "assistant", 10),
            entry("msg_4", "user", last),
        ])
        .with_last_input_tokens(Some(used))
        .with_limit(Some(1000))
}

fn default_run(trigger: Trigger) -> Run<'static> {
    run(trigger, DEFAULT, &|| {})
}

#[test]
fn work_that_frees_enough_leaves_the_conversation_alone() {
    let info = working_conversation()
        .with_last_input_tokens(Some(950))
        .with_limit(Some(1000));

    assert_eq!(settled(&info, DEFAULT), Strategy::PerMessage);
}

#[test]
fn a_context_that_is_mostly_conversation_is_folded_in() {
    let info = filled(90_000, 5_000, 5_000, 950);

    assert_eq!(settled(&info, DEFAULT), Strategy::FullWindow);
    assert_eq!(
        settled(&info, Choice::Named(Strategy::PerMessage)),
        Strategy::PerMessage,
        "a strategy the person named is not second-guessed"
    );
}

/// Seven eighths of 90% of the window is 787 tokens, and three quarters of the
/// context is left once its work is gone.
#[test]
fn the_room_a_compaction_has_to_make_is_seven_eighths_of_the_threshold() {
    let leaving = |used| settled(&filled(70_000, 25_000, 4_990, used), DEFAULT);

    assert_eq!(leaving(1_050), Strategy::PerMessage, "787 is left");
    assert_eq!(leaving(1_051), Strategy::FullWindow, "788 is left");
}

/// Losing the conversation has to buy something. When the last turn is what fills
/// the window, folding the rest in frees next to nothing.
#[test]
fn a_window_filled_by_the_last_turn_does_not_cost_the_conversation() {
    let info = filled(4_000, 5_000, 91_000, 980);

    assert_eq!(settled(&info, DEFAULT), Strategy::PerMessage);
}

/// What is not a message counts too: the conversation here is nine tenths of what was
/// said and a fiftieth of the context, so folding it in would free next to nothing.
#[test]
fn a_context_filled_by_the_system_prompt_does_not_cost_the_conversation() {
    let info = filled(3_600, 200, 200, 49_000).with_limit(Some(50_000));

    assert_eq!(settled(&info, DEFAULT), Strategy::PerMessage);
}

/// A count from before the last edit describes a context that is gone. Acting on it
/// would fold in what the last compaction had just made room for.
#[tokio::test]
async fn a_second_compaction_does_not_act_on_the_count_the_first_one_used() {
    let info = working_conversation()
        .with_last_input_tokens(Some(950))
        .with_limit(Some(1000));
    let session = Fake::new(info, answers("done"));

    let first = compacted(compact(&*session, default_run(Trigger::Manual)).await);
    let second = compact(&*session, default_run(Trigger::Manual)).await;

    assert!(!first.folded);
    assert_eq!(second, Ok(Outcome::Nothing(Strategy::PerMessage)));
}

#[test]
fn without_a_window_or_a_count_nothing_is_folded_in() {
    let full = filled(90_000, 5_000, 5_000, 950);

    for unknown in [
        full.clone().with_limit(None),
        full.with_last_input_tokens(None),
    ] {
        assert_eq!(settled(&unknown, DEFAULT), Strategy::PerMessage);
    }
}

#[test]
fn a_configured_full_window_is_used_however_much_work_there_is() {
    let choice = Choice::Configured {
        strategy: Strategy::FullWindow,
        threshold_percent: 90,
    };

    assert_eq!(
        settled(&working_conversation(), choice),
        Strategy::FullWindow
    );
}

/// The person is told when their messages went, because they did not ask for it.
#[tokio::test]
async fn folding_the_conversation_in_is_reported() {
    let session = Fake::new(filled(90_000, 5_000, 5_000, 950), answers("all of it"));

    let done = compacted(compact(&*session, default_run(Trigger::Auto)).await);

    assert!(done.folded);
    assert_eq!(session.edits.lock().unwrap().len(), 1);
}
