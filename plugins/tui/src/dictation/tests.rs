use crossterm::event::{KeyModifiers, ModifierKeyCode};
use servo_agent_plugin_sdk::{EditingMode, Warning};

use super::*;
use crate::app::Status;
use crate::history::History;

const TALK: (KeyCode, KeyModifiers) = (KeyCode::Char('t'), KeyModifiers::CONTROL);

fn app() -> App {
    App::new("a/model".to_owned(), History::at(None))
}

fn event((code, modifiers): (KeyCode, KeyModifiers), kind: KeyEventKind) -> KeyEvent {
    KeyEvent::new_with_kind(code, modifiers, kind)
}

fn press(app: &mut App, code: KeyCode) -> Action {
    app.key(KeyEvent::new(code, KeyModifiers::NONE))
}

fn hears(app: &mut App, text: &str) {
    app.dictated(Some(DictationEvent::Partial(text.to_owned())));
}

fn settles(app: &mut App, text: &str) {
    app.dictated(Some(DictationEvent::Settled(text.to_owned())));
}

fn listening(app: &App) -> bool {
    app.dictation.as_ref().is_some_and(|on| on.listening)
}

/// An app with `line` in the field that is recording.
fn recording(line: &str) -> App {
    let mut app = app();
    app.input.insert(line);
    app.begin_dictation(None);
    app
}

/// The same, for as long as the key is held, `since` ago.
fn holding(since: Duration) -> App {
    let mut app = app();
    app.begin_dictation(Some(TALK.0));
    let dictating = app.dictation.as_mut().expect("a recording");
    dictating.since = Instant::now().checked_sub(since).expect("a clock");
    app
}

#[test]
fn the_key_asks_for_a_recording_once_however_long_it_is_down() {
    let mut app = app();
    assert_eq!(app.key(event(TALK, KeyEventKind::Press)), Action::Dictate);
    assert_eq!(app.key(event(TALK, KeyEventKind::Repeat)), Action::None);
    app.begin_dictation(None);
    app.key(event(TALK, KeyEventKind::Repeat));
    app.key(event(TALK, KeyEventKind::Release));
    assert!(
        listening(&app),
        "it toggles, so only a second press ends it"
    );
    assert_eq!(app.key(event(TALK, KeyEventKind::Press)), Action::None);
    assert!(!listening(&app));
}

#[test]
fn partial_words_are_replaced_and_settled_ones_stay() {
    let mut app = recording("fix");
    hears(&mut app, "the bug");
    assert_eq!(app.input.text(), "fix the bug");
    assert_eq!(app.input.unsettled(), Some(3..11));
    hears(&mut app, "the bugs in");
    settles(&mut app, "the bugs");
    hears(&mut app, " in main");
    assert_eq!(app.input.text(), "fix the bugs in main");
    assert_eq!(app.input.unsettled(), Some(12..20));
    app.dictated(None);
    assert_eq!(app.input.text(), "fix the bugs", "only settled text stays");
    assert_eq!(app.input.cursor(), 12);
    assert!(app.dictation.is_none());
}

#[test]
fn escape_takes_out_what_was_said_and_does_not_stop_the_turn() {
    let mut app = recording("keep this");
    app.status = Status::Thinking;
    settles(&mut app, "but not this");
    hears(&mut app, " or that");
    assert_eq!(press(&mut app, KeyCode::Esc), Action::None);
    assert_eq!(app.input.text(), "keep this");
    assert!(app.dictation.is_none());
    assert!(matches!(app.status, Status::Thinking));
    assert_eq!(press(&mut app, KeyCode::Esc), Action::Interrupt);
}

#[test]
fn enter_stops_and_sends_nothing_until_the_last_words_settled() {
    let mut app = recording("");
    hears(&mut app, "run the tests");
    assert_eq!(press(&mut app, KeyCode::Enter), Action::None);
    assert!(!listening(&app));
    assert_eq!(press(&mut app, KeyCode::Enter), Action::None);
    settles(&mut app, "Run the tests.");
    app.dictated(None);
    assert_eq!(app.input.text(), "Run the tests.");
    assert_eq!(
        press(&mut app, KeyCode::Enter),
        Action::Send("Run the tests.".to_owned())
    );
}

#[test]
fn typing_stops_it_and_the_last_words_go_before_what_was_typed() {
    let mut app = recording("");
    hears(&mut app, "open the file");
    press(&mut app, KeyCode::Char('!'));
    assert!(!listening(&app));
    settles(&mut app, "Open the file");
    app.dictated(None);
    assert_eq!(app.input.text(), "Open the file!");
    assert_eq!(app.input.cursor(), 14);
}

#[test]
fn words_said_mid_line_do_not_run_into_their_neighbours() {
    let mut app = app();
    app.input.insert("fix the bug");
    for _ in 0.."bug".len() {
        app.input.left();
    }
    app.begin_dictation(None);
    settles(&mut app, "nasty");
    app.dictated(None);
    assert_eq!(app.input.text(), "fix the nasty bug");
}

#[test]
fn a_silent_recording_changes_nothing() {
    let mut app = recording("as it was");
    app.dictated(None);
    assert_eq!(app.input.text(), "as it was");
}

#[test]
fn an_edit_of_the_recorded_words_makes_them_the_persons() {
    let mut app = recording("");
    hears(&mut app, "one two");
    press(&mut app, KeyCode::Backspace);
    settles(&mut app, "One, two");
    assert_eq!(app.input.text(), "one tw");
    assert!(!app.input.dictating());
}

#[test]
fn text_put_ahead_moves_the_recorded_words_with_it() {
    let mut app = recording("");
    hears(&mut app, "later");
    app.input.prepend("sooner\n");
    settles(&mut app, "Later.");
    app.dictated(None);
    assert_eq!(app.input.text(), "sooner\nLater.");
}

#[test]
fn what_a_terminal_would_act_on_is_not_written() {
    let mut app = recording("");
    settles(&mut app, "a\u{1b}[31mb\nc");
    assert_eq!(app.input.text(), "a [31mb c");
}

#[test]
fn scrolling_and_a_modifier_alone_leave_it_on() {
    let mut app = recording("");
    press(&mut app, KeyCode::PageUp);
    press(&mut app, KeyCode::Modifier(ModifierKeyCode::LeftControl));
    assert!(listening(&app));
    press(&mut app, KeyCode::Left);
    assert!(!listening(&app));
}

#[test]
fn a_paste_stops_it() {
    let mut app = recording("");
    app.paste("pasted");
    assert!(!listening(&app));
}

#[test]
fn interrupt_ends_the_turn_when_one_runs_and_the_recording_when_none_does() {
    let interrupt = event(
        (KeyCode::Char('c'), KeyModifiers::CONTROL),
        KeyEventKind::Press,
    );
    let mut app = recording("");
    assert_eq!(app.key(interrupt), Action::None, "it does not leave");
    assert!(app.dictation.is_none());

    let mut app = recording("");
    app.status = Status::Thinking;
    assert_eq!(app.key(interrupt), Action::Interrupt);
    assert!(listening(&app));
}

#[test]
fn a_held_key_records_until_it_is_let_go() {
    let mut app = holding(HELD * 2);
    hears(&mut app, "hello");
    // The modifier went up first, so the report no longer has it.
    let up = event(
        (KeyCode::Char('T'), KeyModifiers::NONE),
        KeyEventKind::Release,
    );
    app.key(up);
    assert!(app.dictation.is_some() && !listening(&app));
    settles(&mut app, "Hello");
    app.key(up);
    app.dictated(None);
    assert_eq!(app.input.text(), "Hello");
}

#[test]
fn a_press_too_short_to_hold_records_nothing_and_says_so() {
    let mut app = holding(Duration::ZERO);
    hears(&mut app, "h");
    app.key(event(TALK, KeyEventKind::Release));
    assert!(app.dictation.is_none());
    assert!(app.input.is_empty());
    assert_eq!(app.dictation_sign(), Some(("Hold to record", Role::Warn)));
    assert!(!app.expire_dictation_note());
    let earlier = Instant::now().checked_sub(NOTE).expect("a clock");
    app.dictation_note = Some(("Hold to record", earlier));
    assert!(app.expire_dictation_note());
    assert_eq!(app.dictation_sign(), None);
}

#[test]
fn losing_the_focus_ends_only_a_held_recording() {
    let mut app = holding(HELD * 2);
    app.dictation_focus_lost();
    assert!(!listening(&app));
    let mut app = recording("");
    app.dictation_focus_lost();
    assert!(listening(&app));
}

#[test]
fn a_failure_keeps_what_was_settled() {
    let mut app = recording("");
    settles(&mut app, "kept");
    hears(&mut app, " lost");
    app.dictated(Some(DictationEvent::Warning(Warning::new("slow", "wait"))));
    assert!(listening(&app));
    app.dictated(Some(DictationEvent::Failed(Warning::new("gone", "retry"))));
    assert_eq!(app.input.text(), "kept");
    assert!(app.dictation.is_none());
}

#[test]
fn the_sign_says_the_microphone_is_on_only_while_it_is() {
    let mut app = recording("");
    assert_eq!(app.dictation_sign(), Some(("● Recording", Role::Alert)));
    app.stop_dictation();
    assert_eq!(
        app.dictation_sign(),
        Some(("Finishing the last words", Role::Dim))
    );
    app.dictated(None);
    assert_eq!(app.dictation_sign(), None);
}

/// An app with vim editing on, in NORMAL on the last character of `line`.
fn in_normal(line: &str) -> App {
    let mut app = app();
    app.edit_as(EditingMode::Vim);
    app.input.insert(line);
    press(&mut app, KeyCode::Esc);
    assert_eq!(app.input.normal(), Some(true));
    app
}

#[test]
fn from_normal_a_recording_goes_on_after_the_cursor_in_insert_and_is_one_step() {
    let mut app = in_normal("Rename it");
    app.begin_dictation(None);
    assert_eq!(app.input.normal(), Some(false));
    hears(&mut app, "then");
    settles(&mut app, "then test");
    app.dictated(None);
    assert_eq!(app.input.text(), "Rename it then test");
    press(&mut app, KeyCode::Esc);
    press(&mut app, KeyCode::Char('u'));
    assert_eq!(app.input.text(), "Rename it");
}

#[test]
fn escape_takes_out_what_was_said_before_it_leaves_insert() {
    let mut app = in_normal("Rename it");
    app.begin_dictation(None);
    hears(&mut app, "then");
    press(&mut app, KeyCode::Esc);
    assert_eq!(app.input.text(), "Rename it");
    assert_eq!(app.input.normal(), Some(false));
    press(&mut app, KeyCode::Esc);
    assert_eq!(app.input.normal(), Some(true));
}

#[test]
fn words_that_settle_in_normal_leave_the_cursor_on_a_character() {
    let mut app = in_normal("Rename it");
    app.begin_dictation(None);
    hears(&mut app, "then");
    app.key(KeyEvent::new(KeyCode::Char('['), KeyModifiers::CONTROL));
    assert!(!listening(&app));
    assert_eq!(app.input.normal(), Some(true));
    settles(&mut app, "then test");
    app.dictated(None);
    assert_eq!(app.input.text(), "Rename it then test");
    assert_eq!(app.input.cursor(), app.input.text().len() - 1);
}
