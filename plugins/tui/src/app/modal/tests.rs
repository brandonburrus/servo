use super::*;
use crate::keymap::Key;

/// An answer is submitted on a plain Enter: the shift-enter that inserts a
/// newline in a turn's prompt is a newline in an answer too, so a command
/// asking for several lines is not handed half of one.
#[test]
fn only_a_plain_enter_submits_an_answer() {
    let keymap = Keymap::default();
    let submits = |key: KeyEvent| submits(keymap.focus(&key), &key);
    assert!(submits(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)));
    assert!(
        submits(KeyEvent::new(KeyCode::Enter, KeyModifiers::CONTROL)),
        "the alternate submit sends an answer too"
    );
    for modifiers in [
        KeyModifiers::SHIFT,
        KeyModifiers::ALT,
        KeyModifiers::SHIFT | KeyModifiers::ALT,
    ] {
        assert!(
            !submits(KeyEvent::new(KeyCode::Enter, modifiers)),
            "{modifiers:?} does not submit the answer"
        );
    }
    assert!(!submits(KeyEvent::new(
        KeyCode::Char('a'),
        KeyModifiers::NONE
    )));
}

/// The Alt+Enter exception is for Enter: a person who moved the alternate
/// submit to `Alt+S` sends an answer with it, and the alt-enter they gave up
/// is nothing.
#[test]
fn an_alternate_submit_moved_to_an_alt_key_submits_the_answer() {
    let mut keys = Keymap::default_keys();
    keys[KeyAction::SubmitAlternate as usize] = vec![Key::parse("alt+s").expect("a key")];
    let keymap = Keymap::from_keys(keys);
    let press = KeyEvent::new(KeyCode::Char('s'), KeyModifiers::ALT);
    assert!(submits(keymap.focus(&press), &press));
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::ALT);
    assert!(
        !submits(keymap.focus(&enter), &enter),
        "the alt-enter given up answers nothing"
    );
}
