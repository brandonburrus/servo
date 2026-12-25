use super::*;
use std::ops::Range;

use servo_agent_sdk::TurnReason;

use crate::input::Input;

fn typed(text: &str) -> Line {
    Line {
        draft: Draft {
            text: text.to_owned(),
            pasted: Vec::new(),
        },
        alternate: false,
    }
}

fn pasted(text: &str) -> Line {
    let mut input = Input::default();
    input.paste(text);
    Line {
        draft: input.take_draft(),
        alternate: false,
    }
}

/// Nothing goes while the bar is down, and after it everything does, in order.
#[test]
fn lines_go_in_the_order_they_were_sent_once_they_may() {
    let mut held = Held::default();
    assert!(!held.takes(), "a line sent now goes now");
    held.bar(Ahead::Answer(None));
    assert!(held.takes());
    held.push(typed("one"));
    held.push(typed("two"));
    assert_eq!(held.next(true), None, "nothing may go yet");
    assert_eq!(held.texts().collect::<Vec<_>>(), ["one", "two"]);

    held.unbar();
    assert!(held.takes(), "a line sent now goes behind the ones waiting");
    assert_eq!(held.next(false), Some(typed("one")));
    assert_eq!(held.next(true), None, "nothing says the one ahead did well");
    assert!(held.ended(Work::Turn, Ending::Done).is_empty());
    assert_eq!(held.next(false), None, "nor has it come to rest");
    assert_eq!(held.next(true), Some(typed("two")));
    assert_eq!(held.next(true), None);
    assert!(!held.takes());
}

/// A command for the shell runs between turns, and what was sent after it stays after it.
#[test]
fn a_command_waits_for_the_session_to_rest_and_so_does_what_is_behind_it() {
    let mut held = Held::default();
    held.push(typed("!make"));
    held.push(typed("fix it"));
    assert_eq!(held.next(false), None);
    assert_eq!(held.next(true), Some(typed("!make")));
    assert!(held.ended(Work::Shell, Ending::Done).is_empty());
    assert_eq!(held.next(true), Some(typed("fix it")));

    // A `!` that was pasted is the model's to read.
    held.push(pasted("!make"));
    assert_eq!(held.next(false), Some(pasted("!make")));
}

/// One line with nothing to put it with cannot be run together with anything.
#[test]
fn one_line_and_an_empty_field_go_back_as_it_was_typed() {
    for line in [
        typed("!ls"),
        typed("/compact"),
        typed("fix it"),
        pasted("/x"),
    ] {
        let draft = line.draft.clone();
        assert_eq!(
            Held::default().take_back(Some(line), true),
            Back {
                field: Some(draft),
                lines: 1,
                history: Vec::new(),
            }
        );
    }
    assert_eq!(Held::default().take_back(None, true), Back::default());
}

/// Otherwise the field takes only words, in order and with their pastes, and each
/// command goes to the history by itself.
#[test]
fn commands_go_to_the_history_and_only_words_share_the_field() {
    let mut held = Held::default();
    held.push(typed("touch X"));
    held.push(pasted("/x"));
    held.push(typed("/compact"));

    let back = held.take_back(Some(typed("!echo one")), true);

    assert_eq!(back.history, ["!echo one", "/compact"]);
    assert_eq!(back.lines, 2);
    assert_eq!(
        back.field,
        Some(Draft {
            text: "touch X\n/x".to_owned(),
            pasted: vec![Range { start: 8, end: 10 }],
        })
    );
    assert!(!held.takes(), "and none is left to send");
}

#[test]
fn a_command_goes_to_the_history_when_the_field_holds_something() {
    let back = Held::default().take_back(Some(typed("!ls")), false);
    assert_eq!(
        back,
        Back {
            field: None,
            lines: 0,
            history: vec!["!ls".to_owned()],
        }
    );
}

/// Whatever two lines are, a field made of both never reads as a command.
#[test]
fn no_field_made_of_two_lines_reads_as_a_command() {
    let lines = [
        ("!a", false),
        ("/b", false),
        ("c", false),
        (" !d", false),
        ("!e", true),
        ("/f", true),
    ];
    let line = |(text, is_paste): (&str, bool)| match is_paste {
        true => pasted(text),
        false => typed(text),
    };
    for first in lines {
        for second in lines {
            for empty in [true, false] {
                let mut held = Held::default();
                held.push(line(second));
                let back = held.take_back(Some(line(first)), empty);
                let Some(draft) = back.field else {
                    continue;
                };
                let field = Line {
                    draft,
                    alternate: false,
                };
                assert!(
                    !field.is_command(),
                    "{first:?} then {second:?}: {:?}",
                    field.draft
                );
            }
        }
    }
}

/// Held `lines`, the first of which has been let go.
fn behind(lines: &[&str]) -> Held {
    let mut held = Held::default();
    for line in lines {
        held.push(typed(line));
    }
    assert_eq!(held.next(true), Some(typed(lines[0])));
    held
}

fn texts(held: &Held) -> Vec<&str> {
    held.texts().collect()
}

#[test]
fn only_the_lines_own_work_can_say_that_it_went_well() {
    for (line, own) in [
        ("say", Work::Turn),
        ("!make", Work::Shell),
        ("/new", Work::Command),
    ] {
        for work in [Work::Turn, Work::Shell, Work::Command] {
            let mut held = behind(&[line, "next"]);
            assert!(held.ended(work, Ending::Done).is_empty());
            assert_eq!(held.next(true).is_some(), work == own, "{line} {work:?}");
            assert!(!held.stalled(true) || work != own, "{line} {work:?}");
        }
    }
}

/// Whatever did not go well, and whatever is said afterwards, nothing that waits is sent.
#[test]
fn work_of_any_kind_that_did_not_go_well_holds_what_waits_for_good() {
    for work in [Work::Turn, Work::Shell, Work::Command] {
        for ending in [Ending::Unsaid, Ending::Failed, Ending::Cancelled] {
            let mut held = behind(&["!make", "next"]);
            assert!(held.ended(work, ending).is_empty());
            assert!(held.ended(Work::Shell, Ending::Done).is_empty());
            assert_eq!(held.next(true), None, "{work:?} {ending:?}");
            assert!(held.stalled(true), "{work:?} {ending:?}");
            assert!(!held.stalled(false), "it has not come to rest");
            assert_eq!(held.came_to(), Some((work, ending)));
        }
    }
}

/// The worst is what is said of it, and of two alike the one that is about the line that
/// was let go.
#[test]
fn what_the_line_ahead_came_to_is_the_worst_that_was_said_of_it() {
    let mut held = Held::default();
    assert_eq!(held.came_to(), None, "nothing was let go");
    held = behind(&["!make", "next"]);
    assert_eq!(held.came_to(), Some((Work::Shell, Ending::Unsaid)));
    let _ = held.ended(Work::Turn, Ending::Failed);
    let _ = held.ended(Work::Shell, Ending::Failed);
    assert_eq!(held.came_to(), Some((Work::Shell, Ending::Failed)));
    let _ = held.ended(Work::Turn, Ending::Failed);
    assert_eq!(held.came_to(), Some((Work::Shell, Ending::Failed)));
    let _ = held.ended(Work::Shell, Ending::Cancelled);
    assert_eq!(held.came_to(), Some((Work::Shell, Ending::Cancelled)));
}

/// A command that did not go well does not go well for having sent a turn first.
#[test]
fn a_command_that_did_not_go_well_holds_what_waits_though_it_sent_a_turn() {
    for ending in [Ending::Unsaid, Ending::Failed, Ending::Cancelled] {
        let mut held = behind(&["/okf", "next"]);
        assert!(held.ended(Work::Command, ending).is_empty());
        held.sends_a_turn();
        assert!(held.ended(Work::Turn, Ending::Done).is_empty());
        assert_eq!(held.next(true), None, "{ending:?}");
    }
}

#[test]
fn a_command_that_exited_with_a_failure_holds_the_commands_and_lets_the_words_go() {
    let mut held = behind(&["!cargo test", "!git push", "fix it", "/compact", "then"]);
    assert_eq!(
        held.ended(Work::Shell, Ending::Exited),
        ["!git push", "/compact"]
    );
    assert_eq!(texts(&held), ["fix it", "then"]);
    // A turn that ends well in between changes nothing of what was held back.
    assert!(held.ended(Work::Turn, Ending::Done).is_empty());
    assert_eq!(held.next(true), Some(typed("fix it")));
}

#[test]
fn a_command_that_sends_a_turn_leaves_the_rest_waiting_on_the_turn() {
    let mut held = behind(&["/okf", "next"]);
    assert!(held.ended(Work::Command, Ending::Done).is_empty());
    held.sends_a_turn();
    assert_eq!(held.next(true), None, "the turn has said nothing");
    assert!(held.ended(Work::Turn, Ending::Done).is_empty());
    assert_eq!(held.next(true), Some(typed("next")));
}

#[test]
fn how_a_command_of_the_persons_ended() {
    let of = |exit, signal, timed_out, interrupted| {
        Ending::of_shell(exit, signal, timed_out, interrupted)
    };
    assert_eq!(of(Some(0), None, false, false), Ending::Done);
    for exited in [
        of(Some(1), None, false, false),
        of(Some(130), None, false, false),
        of(None, Some(9), false, false),
    ] {
        assert_eq!(exited, Ending::Exited);
    }
    for cancelled in [
        of(Some(0), None, false, true),
        of(None, Some(15), false, true),
    ] {
        assert_eq!(cancelled, Ending::Cancelled);
    }
    for failed in [of(Some(1), None, true, false), of(None, None, false, false)] {
        assert_eq!(failed, Ending::Failed);
    }
}

#[test]
fn only_a_completed_turn_did_its_work() {
    assert_eq!(Ending::of_turn(TurnReason::Completed), Ending::Done);
    for (reason, ending) in [
        (TurnReason::Interrupted, Ending::Cancelled),
        (TurnReason::Error, Ending::Failed),
        // A plugin ended it, which is no failure of the turn's.
        (TurnReason::Stopped, Ending::Unsaid),
    ] {
        assert_eq!(Ending::of_turn(reason), ending, "{reason:?}");
    }
}
