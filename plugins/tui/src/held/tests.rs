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
