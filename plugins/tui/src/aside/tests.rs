use crossterm::event::{KeyCode, KeyModifiers};
use servo_agent_sdk::Error;

use super::*;
use crate::keymap::Key;

/// The reply that lands is what the box shows from then on.
#[test]
fn a_pending_box_shows_the_answer_that_lands() {
    let mut open = Aside::pending("btw");
    assert_eq!(open.state, State::Pending);
    open.answer(Ok("because it is lazy".to_owned()));
    assert_eq!(open.state, State::Answered("because it is lazy".to_owned()));
}

/// A reply that failed is shown as the problem it ended in, where the answer
/// would have been.
#[test]
fn a_pending_box_shows_the_failure_that_lands() {
    let mut open = Aside::pending("btw");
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
    let mut open = Aside::pending("btw");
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
    let mut open = Aside::pending("btw");
    open.answer(Ok("an answer".to_owned()));
    open.drew(Shown { rows, page });
    open
}

/// The keys that put the box away: the ones every box on the surface closes
/// with, and Ctrl+C, which closes this one and does nothing more.
#[test]
fn escape_ctrl_c_enter_and_space_close_the_box() {
    for key in [
        press(KeyCode::Esc),
        KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL),
        press(KeyCode::Enter),
        press(KeyCode::Char(' ')),
    ] {
        let mut open = overflowing(30, 10);
        assert!(open.key(Keymap::standard(), &key), "{key:?} closes the box");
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
        (KeyCode::End, 20),
        (KeyCode::Home, 0),
    ] {
        assert!(
            !open.key(Keymap::standard(), &press(code)),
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
        assert!(
            !open.key(Keymap::standard(), &key),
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
    ONCE.get_or_init(|| Palette::new(servo_agent_sdk::palette::Theme::dark(), true, false))
}

/// A band with no room for a box has none drawn, and nothing fails for it: the
/// keys still close what is not there to see.
#[test]
fn a_band_with_no_room_for_a_box_has_no_plan() {
    let open = answered("btw", "Because it is lazy.");
    assert!(
        plan(Rect::new(0, 1, 7, 10), &open, Keymap::standard(), palette()).is_none(),
        "too narrow"
    );
    assert!(
        plan(Rect::new(0, 1, 80, 2), &open, Keymap::standard(), palette()).is_none(),
        "too short"
    );
    assert!(
        plan(Rect::new(0, 1, 8, 3), &open, Keymap::standard(), palette()).is_some(),
        "the least that fits"
    );
}

fn answered(title: &str, text: &str) -> Aside {
    let mut open = Aside::pending(title);
    open.answer(Ok(text.to_owned()));
    open
}

/// The top edge is one width at every width, and a question too long for it is
/// cut before the keys are.
#[test]
fn the_top_edge_is_the_boxs_width_and_cuts_the_question_before_the_keys() {
    let title = "btw: what is the difference between a mutex and a semaphore?";
    for width in 8..=120 {
        let edge = top(
            width,
            title,
            "Esc close \u{b7} \u{2191}\u{2193} scroll",
            palette(),
        );
        assert_eq!(edge.width(), width, "at {width}");
    }
    let text = |width| -> String {
        top(width, title, "Esc close", palette())
            .spans
            .iter()
            .map(|span| span.content.clone())
            .collect()
    };
    let narrow = text(40);
    assert!(narrow.contains('…'), "the question is cut: {narrow}");
    assert!(narrow.contains("Esc close"), "the keys are kept: {narrow}");
    let tiny = text(12);
    assert!(
        !tiny.contains("Esc close"),
        "no room for both: the question stays: {tiny}"
    );
    let roomy = text(100);
    assert!(
        roomy.contains(title) && roomy.contains("Esc close"),
        "{roomy}"
    );
}

/// What is held with a key the box has does not take it away, as in a picker:
/// `Ctrl+J` is still `j`, so a hand that stays on the home row scrolls.
#[test]
fn a_chord_on_a_key_of_the_box_is_that_key() {
    let mut open = overflowing(30, 10);
    assert!(!open.key(
        Keymap::standard(),
        &KeyEvent::new(KeyCode::Char('j'), KeyModifiers::CONTROL)
    ));
    assert_eq!(open.top(), 1);
    assert!(open.key(
        Keymap::standard(),
        &KeyEvent::new(
            KeyCode::Char('c'),
            KeyModifiers::CONTROL | KeyModifiers::ALT
        )
    ));
}

/// The keys are the keymap's, not the box's own: a key a person moved is the one
/// that closes it, and the one it replaced no longer does.
#[test]
fn a_moved_close_key_closes_the_box_and_the_old_one_does_not() {
    let q = Key::parse("q").unwrap();
    let mut keys = Keymap::default_keys();
    keys[KeyAction::AsideClose as usize] = vec![q];
    let keys = Keymap::from_keys(keys);
    let mut open = overflowing(30, 10);
    assert!(open.key(&keys, &press(KeyCode::Char('q'))), "q closes it");
    assert!(
        !open.key(&keys, &press(KeyCode::Enter)),
        "Enter no longer does"
    );
    assert!(open.key(&keys, &press(KeyCode::Esc)), "and Esc still does");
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
        assert!(!open.key(&keys, &event), "{event:?} does not close it");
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
        assert!(
            !open.key(Keymap::standard(), &key),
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

/// The top edge teaches the keys the box answers to, in the words the picker
/// uses: the same on the defaults as it has always read, a moved key named, and
/// a part whose action has no key left out.
#[test]
fn the_edge_names_the_keys_the_box_answers_to() {
    let defaults = Keymap::default();
    assert_eq!(keys_line(&defaults, false), "Esc close");
    assert_eq!(
        keys_line(&defaults, true),
        "Esc close \u{b7} \u{2191}\u{2193} scroll"
    );

    let mut keys = Keymap::default_keys();
    keys[KeyAction::AsideScrollUp as usize] = vec![Key::parse("ctrl+p").unwrap()];
    keys[KeyAction::AsideScrollDown as usize] = vec![Key::parse("ctrl+n").unwrap()];
    let moved = Keymap::from_keys(keys.clone());
    assert_eq!(
        keys_line(&moved, true),
        "Esc close \u{b7} Ctrl+P/Ctrl+N scroll",
        "no arrow is bound, so the keys are named"
    );
    assert_eq!(
        keys_line(&moved, false),
        "Esc close",
        "nothing to scroll, nothing said about it"
    );

    keys[KeyAction::AsideScrollUp as usize].clear();
    keys[KeyAction::AsideScrollDown as usize].clear();
    assert_eq!(
        keys_line(&Keymap::from_keys(keys.clone()), true),
        "Esc close",
        "a box with no scroll key does not teach one"
    );

    keys[KeyAction::AsideCancel as usize].clear();
    keys[KeyAction::AsideClose as usize] = vec![Key::parse("q").unwrap()];
    assert_eq!(
        keys_line(&Keymap::from_keys(keys.clone()), true),
        "q close",
        "the other key that closes it is the one named when the usual ones are gone"
    );
    keys[KeyAction::AsideClose as usize].clear();
    assert_eq!(keys_line(&Keymap::from_keys(keys), true), "");
}

/// A top edge with no keys to say is the question and a rule, as wide as the
/// box, and the box is no wider for keys it does not teach.
#[test]
fn an_edge_with_no_keys_is_the_question_alone() {
    for width in 8..=60 {
        assert_eq!(
            top(width, "btw", "", palette()).width(),
            width,
            "at {width}"
        );
    }
    let said: String = top(30, "btw", "", palette())
        .spans
        .iter()
        .map(|span| span.content.clone())
        .collect();
    assert!(
        said.starts_with("╭ btw ") && !said.contains("close"),
        "{said}"
    );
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
