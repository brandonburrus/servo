use super::*;
use std::ops::Range;

use servo_agent_sdk::TurnReason;

use crate::input::Input;

fn typed(text: &str) -> Line {
    Line {
        draft: Draft {
            text: text.to_owned(),
            pasted: Vec::new(),
            ..Default::default()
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
            ..Default::default()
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

const WORK: [Work; 3] = [Work::Turn, Work::Shell, Work::Command];

/// Everything that can be said to be ahead of a line that is held back.
fn everything_ahead() -> impl Iterator<Item = Ahead> {
    let answers = WORK.map(|work| Ahead::Answer(Some(work)));
    WORK.map(Ahead::Work)
        .into_iter()
        .chain(answers)
        .chain([Ahead::Answer(None)])
}

/// Held `lines`, all of them sent while they had to wait for `ahead`, which is over.
fn sent_behind(ahead: Ahead, lines: &[&str]) -> Held {
    let mut held = Held::default();
    held.bar(ahead);
    for line in lines {
        held.push(typed(line));
    }
    held.unbar();
    held
}

/// Whatever holds lines back, a command among them goes only once the work that was ahead of
/// it is said to have gone well: not when the hold is over, and not when the session rests.
#[test]
fn a_command_that_was_held_waits_for_the_work_it_was_held_behind() {
    for ahead in everything_ahead() {
        let (Ahead::Work(work) | Ahead::Answer(Some(work))) = ahead else {
            let mut held = sent_behind(ahead, &["!deploy"]);
            assert_eq!(held.next(false), None, "it runs between turns");
            assert_eq!(held.next(true), Some(typed("!deploy")), "{ahead:?}");
            continue;
        };
        for command in ["!deploy", "/deploy"] {
            for ending in [
                Ending::Done,
                Ending::Exited,
                Ending::Unsaid,
                Ending::Failed,
                Ending::Cancelled,
            ] {
                let mut held = sent_behind(ahead, &[command]);
                for idle in [false, true] {
                    assert_eq!(held.next(idle), None, "{ahead:?}: nothing is said of it");
                }
                assert!(held.stalled(true) && held.unsaid(), "{ahead:?}");

                let to_history = held.ended(work, ending);
                assert_eq!(to_history.is_empty(), ending != Ending::Exited);
                assert_eq!(held.next(false), None, "{ahead:?} {ending:?}: not at rest");
                let went = held.next(true).is_some();
                assert_eq!(went, ending == Ending::Done, "{ahead:?} {ending:?}");
            }
        }
    }
}

/// What a line waits for is what was ahead when it was sent, whatever holds lines back later.
#[test]
fn what_is_ahead_of_a_line_does_not_change_while_it_waits() {
    for later in everything_ahead() {
        let mut held = Held::default();
        held.bar(Ahead::Work(Work::Shell));
        held.push(typed("!deploy"));
        held.bar(later);
        held.push(typed("then this"));
        held.unbar();
        assert_eq!(held.came_to(), Some((Work::Shell, Ending::Unsaid)));
        assert_eq!(held.next(true), None, "{later:?}");
        assert!(held.ended(Work::Shell, Ending::Done).is_empty());
        assert_eq!(held.next(true), Some(typed("!deploy")), "{later:?}");
    }
}

/// Words that waited for an answer beside a turn join it, unless it went wrong meanwhile.
/// They wait for the end of anything else.
#[test]
fn only_words_sent_beside_a_turn_go_before_its_end() {
    for ahead in everything_ahead() {
        let joins = matches!(ahead, Ahead::Answer(None | Some(Work::Turn)));
        let mut held = sent_behind(ahead, &["and this"]);
        assert_eq!(held.next(false).is_some(), joins, "{ahead:?}");
    }
    for ending in [Ending::Unsaid, Ending::Failed, Ending::Cancelled] {
        let mut held = sent_behind(Ahead::Answer(Some(Work::Turn)), &["and this"]);
        assert!(held.ended(Work::Turn, ending).is_empty());
        assert_eq!(held.next(false), None, "{ending:?}");
        assert!(held.stalled(true), "{ending:?}");
    }
}

/// A line that joined the turn leaves the next one waiting for the turn to go well.
#[test]
fn a_command_behind_words_that_joined_a_turn_waits_for_the_turn() {
    let mut held = sent_behind(Ahead::Answer(Some(Work::Turn)), &["and this", "!deploy"]);
    assert_eq!(held.next(false), Some(typed("and this")));
    assert_eq!(held.next(true), None);
    assert!(held.ended(Work::Turn, Ending::Cancelled).is_empty());
    assert!(held.stalled(true));
}

/// Only what was sent since is taken back, and what waited goes on waiting for the same.
#[test]
fn lines_sent_since_a_position_come_back_and_leave_the_others() {
    let mut held = Held::default();
    held.bar(Ahead::Work(Work::Shell));
    held.push(typed("!deploy"));
    let since = held.position();
    assert_eq!(held.take_back_since(since, true), Back::default());

    held.push(typed("one"));
    held.push(typed("/two"));
    let back = held.take_back_since(since, true);
    assert_eq!(back.field, Some(typed("one").draft));
    assert_eq!(back.history, ["/two"]);
    assert_eq!(texts(&held), ["!deploy"]);
    held.unbar();
    assert_eq!(held.next(true), None, "it still waits for the command");
    assert!(held.ended(Work::Shell, Ending::Done).is_empty());
    assert_eq!(held.next(true), Some(typed("!deploy")));

    // Lines that have gone do not count, and those sent before do not come back.
    held.push(typed("three"));
    assert_eq!(held.take_back_since(since, true).lines, 1);
    assert!(!held.takes());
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
