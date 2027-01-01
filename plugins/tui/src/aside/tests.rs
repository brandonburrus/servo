use crossterm::event::{KeyCode, KeyModifiers};
use servo_agent_plugin_sdk::Error;

use super::*;
use crate::keymap::Key;

/// A side question that waits for its answer, asked with `/btw`.
fn asked(question: &str) -> Aside {
    Aside::pending("a title", Some(format!("/btw {question}")))
}

/// The reply that lands is what the box shows from then on.
#[test]
fn a_pending_box_shows_the_answer_that_lands() {
    let mut open = asked("why");
    assert_eq!(open.state, State::Pending);
    open.answer(Ok("because it is lazy".to_owned()));
    assert_eq!(open.state, State::Answered("because it is lazy".to_owned()));
}

/// A reply that failed is shown as the problem it ended in, where the answer
/// would have been.
#[test]
fn a_pending_box_shows_the_failure_that_lands() {
    let mut open = asked("why");
    open.answer(Err(Error::Other("no route".to_owned())));
    assert_eq!(
        open.state,
        State::Failed {
            problem: "no route".to_owned(),
            hint: "ask again; if the failure repeats, check the session is still running"
                .to_owned(),
        }
    );
}

/// An error that already carries the step under its problem keeps it, so the
/// box says what to do and not only what went wrong.
#[test]
fn a_failure_that_names_its_next_step_keeps_it() {
    let mut open = asked("why");
    open.answer(Err(Error::Secret {
        problem: "the keychain is locked".to_owned(),
        hint: "unlock it and ask again".to_owned(),
    }));
    assert_eq!(
        open.state,
        State::Failed {
            problem: "the keychain is locked".to_owned(),
            hint: "unlock it and ask again".to_owned(),
        }
    );
}

fn press(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

/// A box with an answer of `rows` rows that the last frame had room for
/// `page` of.
fn overflowing(rows: usize, page: usize) -> Aside {
    let mut open = asked("why");
    open.answer(Ok("an answer".to_owned()));
    open.drew(Shown { rows, page });
    open
}

/// `Esc` closes it and `Ctrl+C` stops it, and the keys that send or type a line do neither.
#[test]
fn escape_closes_ctrl_c_stops_and_enter_does_nothing() {
    let ctrl_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
    for (key, outcome) in [
        (press(KeyCode::Esc), Outcome::Close),
        (ctrl_c, Outcome::Stop),
        (press(KeyCode::Enter), Outcome::Stay),
    ] {
        let mut open = overflowing(30, 10);
        assert_eq!(open.key(Keymap::standard(), &key), outcome, "{key:?}");
        assert_eq!(open.top(), 0, "{key:?} does not scroll it");
    }
}

/// An answer can be copied and put in the prompt, and only a failure asked again: a key
/// that has nothing to work on yet does nothing.
#[test]
fn copy_insert_and_retry_work_only_on_what_they_are_for() {
    let keys = ['c', 'p', 'r'].map(|letter| press(KeyCode::Char(letter)));
    let outcomes = |open: &mut Aside| keys.map(|key| open.key(Keymap::standard(), &key));

    let mut open = asked("why");
    assert_eq!(outcomes(&mut open), [const { Outcome::Stay }; 3]);

    open.answer(Ok("**because**".to_owned()));
    assert_eq!(
        outcomes(&mut open),
        [
            Outcome::Copy("**because**".to_owned()),
            Outcome::Insert("**because**".to_owned()),
            Outcome::Stay,
        ]
    );

    open.answer(Err(Error::Other("no route".to_owned())));
    assert_eq!(
        outcomes(&mut open),
        [
            Outcome::Stay,
            Outcome::Stay,
            Outcome::Retry("/btw why".to_owned()),
        ]
    );
}

/// A side question is shown as it was typed, all of it, and another command's by the title
/// it gave. Only a side question can be opened again.
#[test]
fn a_side_question_keeps_every_line_of_what_was_asked() {
    let open = asked("first line\nsecond line");
    assert_eq!(open.question, "first line\nsecond line");
    assert!(open.reopens());

    for line in [None, Some("/float a mutex".to_owned())] {
        let open = Aside::pending("a title", line);
        assert_eq!(open.question, "a title");
        assert!(!open.reopens());
    }
}

/// The age is one whole unit, and a tick asks for a frame only when it reads differently.
#[test]
fn the_age_counts_seconds_then_minutes_then_hours() {
    let mut open = asked("why");
    let mut at = |seconds| {
        open.since = Instant::now()
            .checked_sub(std::time::Duration::from_secs(seconds))
            .expect("the clock goes back that far");
        open.age()
    };
    assert_eq!(at(0), "just now");
    assert_eq!(at(12), "12s ago");
    assert_eq!(at(250), "4m ago");
    assert_eq!(at(7300), "2h ago");

    open.answer(Ok("because".to_owned()));
    assert!(!open.tick(), "it still reads 2h ago");
    open.since = Instant::now();
    assert!(
        open.tick(),
        "it reads just now, which is not what was drawn"
    );
}

/// Half the width and at least fifty columns, against the right edge, and all of a terminal
/// that is narrower than sixty. It is the band's height whatever it holds.
#[test]
fn the_sidebar_is_half_the_band_and_no_narrower_than_fifty_columns() {
    for (width, x, wide) in [
        (140, 70, 70),
        (120, 60, 60),
        (80, 30, 50),
        (60, 10, 50),
        (55, 0, 55),
    ] {
        for open in [
            asked("why"),
            answered("because"),
            answered(&"a\n\n".repeat(80)),
        ] {
            let plan = plan(over(Rect::new(0, 1, width, 18)), &open, palette()).expect("it fits");
            assert_eq!(plan.area, Rect::new(x, 1, wide, 18), "at {width}");
        }
    }
}

/// The arrows and `j`/`k` move one row, a page key a page, and Home and End the
/// ends: the picker's keys, over rows of an answer.
#[test]
fn the_scroll_keys_move_by_a_row_a_page_or_to_an_end() {
    let mut open = overflowing(30, 10);
    for (code, top) in [
        (KeyCode::Down, 1),
        (KeyCode::Char('j'), 2),
        (KeyCode::Up, 1),
        (KeyCode::Char('k'), 0),
        (KeyCode::PageDown, 10),
        (KeyCode::PageUp, 0),
        (KeyCode::Char(' '), 10),
        (KeyCode::PageUp, 0),
        (KeyCode::End, 20),
        (KeyCode::Home, 0),
    ] {
        assert_eq!(
            open.key(Keymap::standard(), &press(code)),
            Outcome::Stay,
            "{code:?} leaves the box up"
        );
        assert_eq!(open.top(), top, "{code:?}");
    }
}

/// Scrolling stops at both ends of the answer rather than wrapping or running
/// past it, and the last page is the one whose last row is the answer's.
#[test]
fn scrolling_stops_at_both_ends_of_the_answer() {
    let mut open = overflowing(30, 10);
    open.key(Keymap::standard(), &press(KeyCode::Up));
    open.key(Keymap::standard(), &press(KeyCode::PageUp));
    assert_eq!(open.top(), 0, "nothing above the first row");
    open.key(Keymap::standard(), &press(KeyCode::End));
    open.key(Keymap::standard(), &press(KeyCode::Down));
    open.key(Keymap::standard(), &press(KeyCode::PageDown));
    assert_eq!(open.top(), 20, "the last page ends on the last row");
    open.key(Keymap::standard(), &press(KeyCode::Up));
    open.key(Keymap::standard(), &press(KeyCode::PageDown));
    assert_eq!(open.top(), 20, "a page past the end lands on it");
}

/// An answer that fits has nowhere to scroll to, whatever is pressed.
#[test]
fn an_answer_that_fits_does_not_scroll() {
    let mut open = overflowing(4, 10);
    for code in [
        KeyCode::Down,
        KeyCode::PageDown,
        KeyCode::End,
        KeyCode::Char('j'),
    ] {
        open.key(Keymap::standard(), &press(code));
    }
    assert_eq!(open.top(), 0);
}

/// Nothing else is the box's: a letter, a tab, an arrow sideways, a chord the
/// field or the transcript has other than to scroll. None of them closes it or moves it, and none of
/// them reaches the field behind it.
#[test]
fn every_other_key_is_ignored() {
    let mut open = overflowing(30, 10);
    open.key(Keymap::standard(), &press(KeyCode::Down));
    for key in [
        press(KeyCode::Char('x')),
        press(KeyCode::Tab),
        press(KeyCode::Left),
        press(KeyCode::Right),
        press(KeyCode::F(1)),
        press(KeyCode::Backspace),
        KeyEvent::new(KeyCode::Char('o'), KeyModifiers::CONTROL),
        KeyEvent::new(KeyCode::Char('J'), KeyModifiers::SHIFT),
    ] {
        assert_eq!(
            open.key(Keymap::standard(), &key),
            Outcome::Stay,
            "{key:?} does not close the box"
        );
        assert_eq!(open.top(), 1, "{key:?} does not move it");
    }
}

/// A terminal that shrank leaves fewer rows to scroll through than the box was
/// scrolled to, and the box is brought back inside them.
#[test]
fn a_frame_that_found_less_to_scroll_pulls_the_box_back() {
    let mut open = overflowing(30, 10);
    open.key(Keymap::standard(), &press(KeyCode::End));
    assert_eq!(open.top(), 20);
    open.drew(Shown { rows: 12, page: 10 });
    assert_eq!(open.top(), 2);
}

/// The aside's failure rows, wrapped to its width.
fn failure_text(problem: &str, hint: &str) -> String {
    let rows = failure(problem, hint, 40, palette());
    rows.iter()
        .map(|row| {
            row.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// A failed aside is feedback like any other: plain prose with one mark per
/// block, controls dropped, and a hint under its problem.
#[test]
fn a_failed_box_draws_plain_problem_and_hint_rows() {
    let text = failure_text("the `model` ended\x07", "check `/status`, then `ask again`");
    assert!(text.starts_with(" ▲ Error: the model ended"), "{text}");
    assert!(
        text.contains("\n ✦ Hint: check /status, then ask again"),
        "{text}"
    );
    assert!(!text.contains('`'), "{text}");
    assert!(!text.contains('\x07'), "{text}");
}

/// A long inline word keeps its mark, label, and prose on one row, with the
/// hint under it on its own marked row.
#[test]
fn a_wrapped_failure_keeps_one_mark_on_its_first_row() {
    let word = "unbroken-token".repeat(8);
    let text = failure_text(&word, &word);
    let marked: Vec<&str> = text
        .lines()
        .filter(|row| row.trim_start().starts_with('▲'))
        .collect();
    assert_eq!(marked.len(), 1, "{text}");
    assert!(marked[0].starts_with(" ▲ Error: unbroken-token"), "{text}");
    assert_eq!(text.matches('▲').count(), 1, "{text}");
    assert_eq!(text.matches('✦').count(), 1, "{text}");
}

fn palette() -> &'static Palette {
    static ONCE: std::sync::OnceLock<Palette> = std::sync::OnceLock::new();
    ONCE.get_or_init(|| Palette::new(servo_agent_plugin_sdk::palette::Theme::dark(), true, false))
}

/// A band with no room for a box has none drawn, and nothing fails for it: the
/// keys still close what is not there to see.
#[test]
fn a_band_with_no_room_for_a_box_has_no_plan() {
    let open = answered("Because it is lazy.");
    assert!(
        plan(Rect::new(0, 1, 7, 10), &open, palette()).is_none(),
        "too narrow"
    );
    assert!(
        plan(Rect::new(0, 1, 80, 2), &open, palette()).is_none(),
        "too short"
    );
    assert!(
        plan(Rect::new(0, 1, 8, 3), &open, palette()).is_some(),
        "the least that fits"
    );
}

fn answered(text: &str) -> Aside {
    let mut open = asked("why");
    open.answer(Ok(text.to_owned()));
    open
}

/// What is held with a key the box has does not take it away, as in a picker:
/// `Ctrl+J` is still `j`, so a hand that stays on the home row scrolls.
#[test]
fn a_chord_on_a_key_of_the_box_is_that_key() {
    let mut open = overflowing(30, 10);
    let ctrl_j = KeyEvent::new(KeyCode::Char('j'), KeyModifiers::CONTROL);
    assert_eq!(open.key(Keymap::standard(), &ctrl_j), Outcome::Stay);
    assert_eq!(open.top(), 1);
    let ctrl_alt_c = KeyEvent::new(
        KeyCode::Char('c'),
        KeyModifiers::CONTROL | KeyModifiers::ALT,
    );
    assert_eq!(open.key(Keymap::standard(), &ctrl_alt_c), Outcome::Stop);
}

/// The keys are the keymap's, not the box's own: a key a person gives the close action
/// closes it, beside the one that always does.
#[test]
fn a_key_given_to_the_close_action_closes_the_box() {
    let mut keys = Keymap::default_keys();
    keys[KeyAction::AsideClose as usize] = vec![Key::parse("q").unwrap()];
    let keys = Keymap::from_keys(keys);
    let mut open = overflowing(30, 10);
    for code in [KeyCode::Char('q'), KeyCode::Esc] {
        assert_eq!(open.key(&keys, &press(code)), Outcome::Close, "{code:?}");
    }
}

/// The same for the keys that scroll, and for the ones that page and jump.
#[test]
fn a_moved_scroll_key_scrolls_the_box_and_the_old_one_does_not() {
    let mut keys = Keymap::default_keys();
    keys[KeyAction::AsideScrollDown as usize] = vec![Key::parse("n").unwrap()];
    keys[KeyAction::AsideBottom as usize] = vec![Key::parse("ctrl+g").unwrap()];
    let keys = Keymap::from_keys(keys);
    let mut open = overflowing(30, 10);
    open.key(&keys, &press(KeyCode::Char('n')));
    assert_eq!(open.top(), 1, "n scrolls down");
    open.key(&keys, &press(KeyCode::Char('j')));
    open.key(&keys, &press(KeyCode::Down));
    assert_eq!(open.top(), 1, "j and Down no longer do");
    open.key(
        &keys,
        &KeyEvent::new(KeyCode::Char('g'), KeyModifiers::CONTROL),
    );
    assert_eq!(open.top(), 20, "and the end is where it was moved to");
    open.key(&keys, &press(KeyCode::End));
    assert_eq!(open.top(), 20, "End jumps nowhere now");
}

/// A key given to another place is not the box's: the picker's letter and the
/// field's chord do nothing in it, and a key the box was left with none for
/// does nothing either.
#[test]
fn a_key_given_to_another_place_does_nothing_in_the_box() {
    let mut keys = Keymap::default_keys();
    keys[KeyAction::PickerNext as usize] = vec![Key::parse("n").unwrap()];
    keys[KeyAction::Submit as usize] = vec![Key::parse("ctrl+s").unwrap()];
    keys[KeyAction::AsideTop as usize].clear();
    let keys = Keymap::from_keys(keys);
    let mut open = overflowing(30, 10);
    open.key(&keys, &press(KeyCode::Down));
    for event in [
        press(KeyCode::Char('n')),
        KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL),
        press(KeyCode::Home),
    ] {
        assert_eq!(
            open.key(&keys, &event),
            Outcome::Stay,
            "{event:?} does not close it"
        );
        assert_eq!(open.top(), 1, "{event:?} does not move it");
    }
}

/// The keys that scroll the transcript scroll the box as well, by a line, half
/// a page, a page, and to either end, wherever the person has moved them.
#[test]
fn the_transcripts_scroll_keys_scroll_the_box() {
    let control = KeyModifiers::CONTROL;
    let mut open = overflowing(30, 10);
    for (code, modifiers, top) in [
        (KeyCode::Char('d'), control, 5),
        (KeyCode::Char('f'), control, 15),
        (KeyCode::Char('u'), control, 10),
        (KeyCode::Char('b'), control, 0),
        (KeyCode::Down, control | KeyModifiers::SHIFT, 1),
        (KeyCode::Down, KeyModifiers::SHIFT, 6),
        (KeyCode::Up, control | KeyModifiers::SHIFT, 5),
        (KeyCode::End, control, 20),
        (KeyCode::Home, control, 0),
    ] {
        let key = KeyEvent::new(code, modifiers);
        assert_eq!(
            open.key(Keymap::standard(), &key),
            Outcome::Stay,
            "{key:?} does not close it"
        );
        assert_eq!(open.top(), top, "{key:?}");
    }

    let mut keys = Keymap::default_keys();
    keys[KeyAction::ScrollHalfPageDown as usize] = vec![Key::parse("ctrl+t").unwrap()];
    let keys = Keymap::from_keys(keys);
    open.key(&keys, &KeyEvent::new(KeyCode::Char('d'), control));
    assert_eq!(open.top(), 0, "a key that was moved away is not one");
    open.key(&keys, &KeyEvent::new(KeyCode::Char('t'), control));
    assert_eq!(open.top(), 5);
}

/// The wheel is the box's only while there is more of the answer than it shows.
#[test]
fn the_wheel_scrolls_an_answer_that_overflows_and_no_other() {
    let mut open = overflowing(30, 10);
    assert_eq!(open.wheel(true, 2), Some(true));
    assert_eq!(open.top(), 2);
    assert_eq!(open.wheel(false, 2), Some(true));
    assert_eq!(
        open.wheel(false, 2),
        Some(false),
        "held at the top, not passed on"
    );
    assert_eq!(overflowing(5, 10).wheel(true, 2), None);
}
