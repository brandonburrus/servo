use super::*;
use std::ops::Range;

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
    held.bar();
    assert!(held.takes());
    held.push(typed("one"));
    held.push(typed("two"));
    assert_eq!(held.next(true), None, "nothing may go yet");
    assert_eq!(held.texts().collect::<Vec<_>>(), ["one", "two"]);

    held.unbar();
    assert!(held.takes(), "a line sent now goes behind the ones waiting");
    assert_eq!(held.next(false), Some(typed("one")));
    assert_eq!(held.next(false), Some(typed("two")));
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
    assert_eq!(held.next(false), Some(typed("fix it")));

    // A `!` that was pasted is the model's to read.
    held.push(pasted("!make"));
    assert_eq!(held.next(false), Some(pasted("!make")));
}

/// Lines that come back are one draft, with what was pasted into each still pasted.
#[test]
fn lines_taken_back_are_one_draft_that_knows_its_pastes() {
    let mut held = Held::default();
    assert_eq!(held.take_back(), None, "there is nothing to give back");
    held.push(typed("one"));
    held.push(pasted("/x"));
    held.push(typed("three"));
    assert_eq!(
        held.take_back(),
        Some(Draft {
            text: "one\n/x\nthree".to_owned(),
            pasted: vec![Range { start: 4, end: 6 }],
        })
    );
    assert!(!held.takes(), "and none is left to send");
}
