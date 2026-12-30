use super::*;

fn key(text: &str) -> Key {
    Key::parse(text).unwrap_or_else(|error| panic!("{text}: {error}"))
}

fn press(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
    KeyEvent::new(code, modifiers)
}

/// A default that does not parse is a key nobody can press, and it would only
/// show as an action with nothing to run it.
#[test]
fn every_default_key_parses_and_is_written_in_its_own_spelling() {
    for def in DEFS {
        // These are in `Ctrl+K`, and have a key once a person gives them one.
        let none = [
            KeyAction::SessionsKeep,
            KeyAction::SessionsExport,
            KeyAction::SessionsArchive,
        ]
        .contains(&def.action);
        // `Esc` closes an answer, and a second key for it is the person's to give.
        assert!(
            def.action == KeyAction::AsideClose || def.keys.is_empty() == none,
            "the keys {} starts on",
            def.id
        );
        for text in def.keys {
            let parsed = key(text);
            assert_eq!(
                parsed.to_string(),
                *text,
                "{} is not written the way it is spelled back",
                def.id
            );
        }
    }
}

/// The row an action reads is its own: a macro keeps the enum and the table in
/// step, and this keeps a row from being read for another action.
#[test]
fn an_action_reads_its_own_row() {
    for (at, def) in DEFS.iter().enumerate() {
        assert_eq!(def.action as usize, at, "{} is out of order", def.id);
        assert_eq!(def.action.def().id, def.id);
    }
}

/// No two actions of a set start on one key, or the table would hold a conflict
/// before a person had written a line.
#[test]
fn the_defaults_hold_no_conflict() {
    for (at, first) in DEFS.iter().enumerate() {
        for second in &DEFS[at + 1..] {
            if !first.context.competes_with(second.context) {
                continue;
            }
            for text in first.keys {
                assert!(
                    !second.keys.contains(text),
                    "{} and {} both start on {text}",
                    first.action,
                    second.action
                );
            }
        }
    }
}

#[test]
fn a_key_is_written_in_any_order_and_any_case() {
    assert_eq!(key("Shift+Ctrl+Up").to_string(), "ctrl+shift+up");
    assert_eq!(key("OPTION+enter"), key("alt+enter"));
    assert_eq!(key("control+a"), key("ctrl+a"));
    assert_eq!(key("Del"), key("delete"));
    assert_eq!(key("space").to_string(), "space");
    assert_eq!(key("ctrl+plus").to_string(), "ctrl+plus");
    assert_eq!(key("f12").to_string(), "f12");
}

#[test]
fn a_key_that_cannot_be_read_says_why() {
    for (text, said) in [
        ("", "empty"),
        ("ctrl+", "no key"),
        ("ctrl++a", "empty part"),
        ("hyper+a", "not a modifier"),
        ("ctrl+ctrl+a", "twice"),
        ("ctrl+shift+a", "character"),
        ("f13", "not a key"),
        ("ctrl+tabby", "not a key"),
    ] {
        let error = Key::parse(text).expect_err(text);
        assert!(error.contains(said), "{text}: {error}");
    }
}

/// A terminal that cannot tell `Ctrl+Shift+A` from `Ctrl+A` is not one a
/// binding disagrees with, and a shifted letter is the letter's own case.
#[test]
fn a_character_carries_its_case_and_never_shift() {
    let held = KeyModifiers::CONTROL | KeyModifiers::SHIFT;
    assert_eq!(Key::of(&press(KeyCode::Char('A'), held)), key("ctrl+a"));
    assert_eq!(
        Key::of(&press(KeyCode::Char('J'), KeyModifiers::SHIFT)),
        Key {
            code: KeyCode::Char('J'),
            modifiers: KeyModifiers::NONE
        },
        "a capital typed is the capital, which no binding names"
    );
    assert_eq!(
        Key::of(&press(KeyCode::BackTab, KeyModifiers::SHIFT)),
        key("shift+tab")
    );
}

/// A modifier no binding can carry is still part of the key it was pressed
/// with: `Super+Enter` is not `Enter`, so it answers and sends nothing, while
/// a named key still falls back to the form it would be without it.
#[test]
fn a_modifier_no_binding_names_never_turns_a_key_into_the_plain_one() {
    let keys = Keymap::default();
    for held in [
        KeyModifiers::SUPER,
        KeyModifiers::HYPER,
        KeyModifiers::META,
        KeyModifiers::SUPER | KeyModifiers::SHIFT,
    ] {
        let enter = press(KeyCode::Enter, held);
        assert_eq!(keys.focus(&enter), None, "{held:?}");
        assert_eq!(keys.completion(&enter), None, "{held:?}");
        assert_eq!(keys.approval(&enter), None, "{held:?}");
        assert_eq!(
            keys.picker(&enter),
            Some(KeyAction::PickerChoose),
            "{held:?}"
        );
        assert_eq!(
            keys.approval(&press(KeyCode::Down, held)),
            None,
            "{held:?} is the field's, never an answer"
        );
    }
    assert_eq!(
        keys.focus(&press(
            KeyCode::Up,
            KeyModifiers::SHIFT | KeyModifiers::SUPER
        )),
        Some(KeyAction::ScrollHalfPageUp),
        "without the modifier nothing names, it is the key it holds"
    );
    assert_eq!(
        keys.focus(&press(
            KeyCode::Char('c'),
            KeyModifiers::CONTROL | KeyModifiers::SUPER
        )),
        Some(KeyAction::Interrupt)
    );
}

/// A key held with more than a binding names is the nearest binding it holds, so
/// the keys that used to scroll with any extra modifier still do.
#[test]
fn a_key_with_extra_modifiers_is_the_nearest_key_it_holds() {
    let keys = Keymap::default();
    let focus = |code, modifiers| keys.focus(&press(code, modifiers));
    let ctrl = KeyModifiers::CONTROL;
    let alt = KeyModifiers::ALT;
    let shift = KeyModifiers::SHIFT;
    assert_eq!(
        focus(KeyCode::Up, alt | shift),
        Some(KeyAction::ScrollHalfPageUp)
    );
    assert_eq!(
        focus(KeyCode::Down, ctrl | alt | shift),
        Some(KeyAction::ScrollLineDown)
    );
    assert_eq!(focus(KeyCode::Home, ctrl | shift), Some(KeyAction::Top));
    assert_eq!(focus(KeyCode::Home, ctrl | alt), Some(KeyAction::Top));
    assert_eq!(focus(KeyCode::End, ctrl | shift), Some(KeyAction::Follow));
    assert_eq!(focus(KeyCode::Home, shift), Some(KeyAction::LineStart));
    assert_eq!(
        focus(KeyCode::Char('c'), ctrl | alt),
        Some(KeyAction::Interrupt),
        "a character keeps its Ctrl and loses what is extra"
    );
    assert_eq!(focus(KeyCode::Char('c'), alt), None, "Alt+C is not Ctrl+C");
    assert_eq!(focus(KeyCode::Char('q'), ctrl), None, "Ctrl+Q is not Q");
}

#[test]
fn tab_moves_through_the_list_however_it_is_held() {
    let keys = Keymap::default();
    for (held, does) in [
        (KeyModifiers::NONE, KeyAction::CompletionNext),
        (KeyModifiers::SHIFT, KeyAction::CompletionPrevious),
        (
            KeyModifiers::CONTROL | KeyModifiers::ALT,
            KeyAction::CompletionNext,
        ),
    ] {
        assert_eq!(
            keys.completion(&press(KeyCode::Tab, held)),
            Some(does),
            "{held:?}"
        );
    }
}

#[test]
fn a_key_is_looked_up_as_pressed_and_then_without_what_is_held() {
    let keys = Keymap::default();
    let focus = |code, modifiers| keys.focus(&press(code, modifiers));
    assert_eq!(
        focus(KeyCode::Up, KeyModifiers::SHIFT),
        Some(KeyAction::ScrollHalfPageUp)
    );
    assert_eq!(
        focus(KeyCode::Up, KeyModifiers::CONTROL | KeyModifiers::SHIFT),
        Some(KeyAction::ScrollLineUp)
    );
    assert_eq!(
        focus(KeyCode::Left, KeyModifiers::ALT),
        Some(KeyAction::CursorLeft),
        "nothing is bound to Alt+Left, so it is Left"
    );
    assert_eq!(
        focus(KeyCode::PageUp, KeyModifiers::SHIFT),
        Some(KeyAction::PageUp)
    );
    assert_eq!(
        focus(KeyCode::Esc, KeyModifiers::SHIFT),
        Some(KeyAction::Cancel)
    );
}

#[test]
fn enter_and_characters_never_fall_back_to_what_they_are_without_a_modifier() {
    let keys = Keymap::default();
    let focus = |code, modifiers| keys.focus(&press(code, modifiers));
    assert_eq!(
        focus(KeyCode::Enter, KeyModifiers::CONTROL | KeyModifiers::SHIFT),
        None,
        "a modified Enter that means nothing does not send"
    );
    assert_eq!(focus(KeyCode::Char('j'), KeyModifiers::CONTROL), None);
    assert_eq!(focus(KeyCode::Char('x'), KeyModifiers::ALT), None);
    assert_eq!(focus(KeyCode::Char('x'), KeyModifiers::NONE), None);
}

#[test]
fn the_list_takes_exactly_its_keys_and_a_box_ignores_what_is_held() {
    let keys = Keymap::default();
    assert_eq!(
        keys.completion(&press(KeyCode::Up, KeyModifiers::NONE)),
        Some(KeyAction::CompletionPrevious)
    );
    assert_eq!(
        keys.completion(&press(KeyCode::Up, KeyModifiers::SHIFT)),
        None,
        "Shift+Up is the transcript's, not the list's"
    );
    assert_eq!(
        keys.picker(&press(KeyCode::Char('j'), KeyModifiers::CONTROL)),
        Some(KeyAction::PickerNext)
    );
    assert_eq!(
        keys.picker(&press(KeyCode::Char('J'), KeyModifiers::SHIFT)),
        None,
        "a capital is not the letter"
    );
    assert_eq!(
        keys.approval(&press(KeyCode::Down, KeyModifiers::SHIFT)),
        None,
        "a held modifier makes the key the field's"
    );
    assert_eq!(
        keys.approval(&press(KeyCode::Esc, KeyModifiers::SHIFT)),
        Some(KeyAction::ApprovalDeny),
        "refusing needs no care"
    );
    for (code, action) in [
        (KeyCode::PageUp, KeyAction::ApprovalPageUp),
        (KeyCode::PageDown, KeyAction::ApprovalPageDown),
    ] {
        assert_eq!(
            keys.approval(&press(code, KeyModifiers::NONE)),
            Some(action)
        );
    }
}

/// A picker opens because somebody asked for it, so letters read it. The question asked
/// before a session comes up by itself, where they are a line being typed.
#[test]
fn letters_and_space_answer_a_picker_and_not_the_startup_question() {
    let keys = Keymap::default();
    for (typed, action) in [
        ('j', KeyAction::PickerNext),
        ('k', KeyAction::PickerPrevious),
        (' ', KeyAction::PickerChoose),
    ] {
        let typed = press(KeyCode::Char(typed), KeyModifiers::NONE);
        assert_eq!(keys.picker(&typed), Some(action));
        assert_eq!(keys.startup(&typed), None, "{typed:?}");
    }
}

/// The floated answer is a place of its own: its keys are looked up in it and
/// nowhere else, and a letter is bindable there because it has nothing to type
/// into.
#[test]
fn the_aside_is_a_context_that_stands_alone() {
    assert_eq!(Context::from_id("aside"), Some(Context::Aside));
    assert_eq!(Context::Aside.id(), "aside");
    assert!(Context::Aside.binds_characters());
    for other in [
        Context::Prompt,
        Context::Transcript,
        Context::Completion,
        Context::Picker,
        Context::Approval,
    ] {
        assert!(
            !Context::Aside.competes_with(other),
            "a key bound in the box is no conflict with one bound in {other:?}"
        );
    }
}

/// The force-stop pop-up is a context of its own: its keys are looked up in it
/// alone and a letter is bindable there because it has nothing to type into.
#[test]
fn the_force_stop_popup_is_a_context_that_stands_alone() {
    assert_eq!(Context::from_id("force_stop"), Some(Context::ForceStop));
    assert_eq!(Context::ForceStop.id(), "force_stop");
    assert!(Context::ForceStop.binds_characters());
    for other in [
        Context::Prompt,
        Context::Transcript,
        Context::Completion,
        Context::Picker,
        Context::Approval,
        Context::Aside,
    ] {
        assert!(
            !Context::ForceStop.competes_with(other),
            "a key bound in the pop-up is no conflict with one bound in {other:?}"
        );
    }
}

#[test]
fn the_force_stop_popup_answers_confirm_and_cancel_on_its_own_keys() {
    let keys = Keymap::default();
    let none = KeyModifiers::NONE;
    assert_eq!(
        keys.force_stop(&press(KeyCode::Enter, none)),
        Some(KeyAction::ForceStopConfirm)
    );
    assert_eq!(
        keys.force_stop(&press(KeyCode::Esc, none)),
        Some(KeyAction::ForceStopCancel)
    );
    assert_eq!(
        keys.force_stop(&press(KeyCode::Char('c'), KeyModifiers::CONTROL)),
        Some(KeyAction::ForceStopCancel)
    );
    assert_eq!(keys.force_stop(&press(KeyCode::Char('x'), none)), None);
}

/// What the box answers to by default: the keys its edge teaches, the picker's
/// for moving and closing, and the transcript's for paging and the ends.
#[test]
fn the_box_answers_to_its_default_keys() {
    let keys = Keymap::default();
    let aside = |code, modifiers| keys.aside(&press(code, modifiers));
    let none = KeyModifiers::NONE;
    for (code, modifiers, action) in [
        (KeyCode::Esc, none, KeyAction::AsideCancel),
        (
            KeyCode::Char('c'),
            KeyModifiers::CONTROL,
            KeyAction::AsideStop,
        ),
        (KeyCode::Char('c'), none, KeyAction::AsideCopy),
        (KeyCode::Char('p'), none, KeyAction::AsideInsert),
        (KeyCode::Char('r'), none, KeyAction::AsideRetry),
        (KeyCode::Char(' '), none, KeyAction::AsidePageDown),
        (KeyCode::Up, none, KeyAction::AsideScrollUp),
        (KeyCode::Char('k'), none, KeyAction::AsideScrollUp),
        (KeyCode::Down, none, KeyAction::AsideScrollDown),
        (KeyCode::Char('j'), none, KeyAction::AsideScrollDown),
        (KeyCode::PageUp, none, KeyAction::AsidePageUp),
        (KeyCode::PageDown, none, KeyAction::AsidePageDown),
        (KeyCode::Home, none, KeyAction::AsideTop),
        (KeyCode::End, none, KeyAction::AsideBottom),
    ] {
        assert_eq!(aside(code, modifiers), Some(action), "{code:?}");
    }
}

/// A key the box has no row for is nothing, whatever another place does with it:
/// the field's keys, the transcript's, and a letter all stay out, and what the
/// box does with its own keys is not done by the other places.
#[test]
fn a_key_bound_in_another_place_does_not_reach_the_box() {
    let keys = Keymap::default();
    let none = KeyModifiers::NONE;
    let ctrl = KeyModifiers::CONTROL;
    for (code, modifiers) in [
        (KeyCode::Tab, none),
        (KeyCode::Enter, none),
        (KeyCode::Char('x'), none),
        (KeyCode::Char('o'), ctrl),
        (KeyCode::Char('e'), ctrl),
        (KeyCode::Char('u'), ctrl),
        (KeyCode::Backspace, none),
        (KeyCode::Delete, none),
        (KeyCode::Left, none),
        (KeyCode::Char('J'), KeyModifiers::SHIFT),
    ] {
        assert_eq!(
            keys.aside(&press(code, modifiers)),
            None,
            "{code:?} with {modifiers:?} is not the box's"
        );
    }
    assert_eq!(keys.focus(&press(KeyCode::Char('k'), none)), None);
    assert_eq!(keys.completion(&press(KeyCode::PageDown, none)), None);
    assert_eq!(keys.picker(&press(KeyCode::PageDown, none)), None);
    assert_eq!(keys.approval(&press(KeyCode::Char('j'), none)), None);
}

/// What is held with a key the box has is ignored, as it is in a picker: the
/// box has nothing to type into, and `Ctrl+Alt+C` is still the Ctrl+C that
/// stops the question.
#[test]
fn what_is_held_with_a_key_of_the_box_does_not_take_it_away() {
    let keys = Keymap::default();
    let ctrl_alt = KeyModifiers::CONTROL | KeyModifiers::ALT;
    assert_eq!(
        keys.aside(&press(KeyCode::Char('c'), ctrl_alt)),
        Some(KeyAction::AsideStop)
    );
    assert_eq!(
        keys.aside(&press(KeyCode::Esc, KeyModifiers::SHIFT)),
        Some(KeyAction::AsideCancel)
    );
    assert_eq!(
        keys.aside(&press(KeyCode::Down, KeyModifiers::SUPER)),
        Some(KeyAction::AsideScrollDown)
    );
}

/// The key a hint names for closing the box is the one that always does, and a
/// map that has lost it names the other, or none.
#[test]
fn the_key_that_closes_the_box_is_named_from_the_map() {
    assert_eq!(Keymap::default().closing(), Some(key("esc")));
    let mut keys = Keymap::default_keys();
    keys[KeyAction::AsideCancel as usize].clear();
    keys[KeyAction::AsideClose as usize] = vec![key("q")];
    assert_eq!(
        Keymap::from_keys(keys.clone()).closing(),
        Some(key("q")),
        "the next key that closes it"
    );
    keys[KeyAction::AsideClose as usize].clear();
    assert_eq!(Keymap::from_keys(keys).closing(), None);
}

#[test]
fn the_alternate_submit_holds_the_modifiers_its_keys_do() {
    assert_eq!(
        Keymap::default().alternate_modifiers(),
        KeyModifiers::CONTROL | KeyModifiers::ALT
    );
    let mut keys = Keymap::default_keys();
    keys[KeyAction::SubmitAlternate as usize] = vec![key("alt+enter")];
    assert_eq!(
        Keymap::from_keys(keys).alternate_modifiers(),
        KeyModifiers::ALT
    );
}

#[test]
fn a_hint_teaches_the_first_key_the_terminal_can_send() {
    let keys = Keymap::default();
    assert_eq!(
        keys.teachable(KeyAction::SubmitAlternate, true),
        Some(key("ctrl+enter"))
    );
    assert_eq!(
        keys.teachable(KeyAction::SubmitAlternate, false),
        Some(key("alt+enter")),
        "Ctrl+Enter is Enter on a terminal that reports only what it always did"
    );
    let mut none = Keymap::default_keys();
    none[KeyAction::Newline as usize].clear();
    assert_eq!(
        Keymap::from_keys(none).teachable(KeyAction::Newline, true),
        None
    );
}

#[test]
fn caps_name_the_modifiers_in_one_order() {
    assert_eq!(key("shift+ctrl+up").caps(), ["Ctrl", "Shift", "Up"]);
    assert_eq!(key("alt+enter").caps(), [ALT, "Enter"]);
    assert_eq!(key("ctrl+o").caps(), ["Ctrl", "O"]);
    assert_eq!(key("space").caps(), ["Space"], "a name, not a blank cap");
    assert_eq!(key("j").caps(), ["j"], "a letter alone is as it is typed");
    assert_eq!(key("f5").caps(), ["F5"]);
    assert_eq!(caps(&["Ctrl", "R"]), ["Ctrl", "R"]);
}

#[test]
fn typing_is_a_character_with_nothing_held_that_changes_it() {
    assert!(key("a").is_typing());
    assert!(key("space").is_typing());
    assert!(!key("ctrl+a").is_typing());
    assert!(!key("alt+x").is_typing());
    assert!(!key("enter").is_typing());
}

/// Only a key the file can write and read back as itself can be bound: Super is
/// not a modifier a binding names, and a lone modifier or a lock key is not a key at all.
#[test]
fn only_a_key_that_reads_back_as_itself_can_be_bound() {
    let of = |code, modifiers| Key::of(&press(code, modifiers));
    assert!(of(KeyCode::Enter, KeyModifiers::NONE).bindable());
    assert!(of(KeyCode::Char('j'), KeyModifiers::ALT).bindable());
    assert!(of(KeyCode::Char(' '), KeyModifiers::CONTROL).bindable());
    assert!(of(KeyCode::Char('+'), KeyModifiers::ALT).bindable());
    assert!(of(KeyCode::BackTab, KeyModifiers::SHIFT).bindable());
    assert!(of(KeyCode::F(12), KeyModifiers::NONE).bindable());
    for held in [KeyModifiers::SUPER, KeyModifiers::HYPER, KeyModifiers::META] {
        assert!(!of(KeyCode::Enter, held).bindable(), "{held:?}");
        assert!(!of(KeyCode::Char('j'), held | KeyModifiers::CONTROL).bindable());
    }
    for capital in ['J', 'A'] {
        let typed = of(KeyCode::Char(capital), KeyModifiers::SHIFT);
        assert!(typed.bindable(), "{capital}");
        assert_ne!(
            typed,
            of(
                KeyCode::Char(capital.to_ascii_lowercase()),
                KeyModifiers::NONE
            )
        );
    }
    let two = of(KeyCode::Char('İ'), KeyModifiers::SHIFT);
    assert!(!two.bindable(), "it is two letters when it is small");
    assert!(!of(KeyCode::F(13), KeyModifiers::NONE).bindable());
    assert!(!of(KeyCode::CapsLock, KeyModifiers::NONE).bindable());
    assert!(
        !of(
            KeyCode::Modifier(crossterm::event::ModifierKeyCode::LeftControl),
            KeyModifiers::NONE
        )
        .bindable()
    );
}

#[test]
fn a_letter_held_with_ctrl_is_another_key_in_the_list_of_sessions() {
    assert!(Context::Sessions.binds_characters());
    let keys = Keymap::standard();
    let none = KeyModifiers::NONE;
    let ctrl = KeyModifiers::CONTROL;
    for (letter, held, action) in [
        ('k', none, Some(KeyAction::SessionsPrevious)),
        ('k', ctrl, Some(KeyAction::SessionsMore)),
        ('j', ctrl, None),
        ('/', none, Some(KeyAction::SessionsSearch)),
        ('/', KeyModifiers::SHIFT, Some(KeyAction::SessionsSearch)),
        ('x', none, Some(KeyAction::SessionsDelete)),
        ('x', ctrl, Some(KeyAction::SessionsStop)),
        ('z', none, None),
    ] {
        let key = press(KeyCode::Char(letter), held);
        assert_eq!(keys.sessions(&key), action, "{letter} {held:?}");
    }
}

#[test]
fn the_list_of_agents_is_a_context_that_stands_alone() {
    assert_eq!(Context::from_id("agents"), Some(Context::Agents));
    assert!(Context::Agents.binds_characters());
    assert_eq!(Context::Agents.set(), Context::Agents);
    let keys = Keymap::standard();
    let none = KeyModifiers::NONE;
    for (code, modifiers, action) in [
        (KeyCode::Up, none, Some(KeyAction::AgentsPrevious)),
        (KeyCode::Char('j'), none, Some(KeyAction::AgentsNext)),
        (KeyCode::Enter, none, Some(KeyAction::AgentsOpen)),
        (KeyCode::Char('x'), none, Some(KeyAction::AgentsStop)),
        (KeyCode::Esc, none, Some(KeyAction::AgentsClose)),
        (
            KeyCode::Char('c'),
            KeyModifiers::CONTROL,
            Some(KeyAction::AgentsClose),
        ),
        (KeyCode::Char('y'), none, None),
    ] {
        assert_eq!(keys.agents(&press(code, modifiers)), action, "{code:?}");
    }
    // What opens, answers, and leaves stays where it is; the rest can move.
    let fixed: Vec<&str> = DEFS
        .iter()
        .filter(|def| def.context == Context::Agents && def.fixed)
        .map(|def| def.id)
        .collect();
    assert_eq!(fixed, ["open", "close"]);
}

#[test]
fn a_key_in_symbols_is_one_cap_and_one_with_shift_is_in_words() {
    name_keys(KeyNames::Symbols);
    assert_eq!(key("alt+ctrl+up").caps(), ["⌃⌥Up"]);
    assert_eq!(key("shift+enter").caps(), ["Shift", "Enter"]);
    assert_eq!(key("shift+ctrl+up").spelled(), "Ctrl+Shift+Up");
    assert_eq!(key("shift+ctrl+up").in_symbols(), "⌃⇧Up");
    assert_eq!(key("alt+enter").spelled(), "⌥Enter");
    assert_eq!(key("ctrl+pageup").spelled(), "⌃PageUp");
    assert_eq!(key("j").spelled(), "j");
    assert_eq!(caps(&["Ctrl", "R"]), ["⌃R"]);
    assert_eq!(caps(&["Enter"]), ["Enter"]);
    // Tests say the words on every system, so that they pass on a Mac.
    for words in [KeyNames::Symbols, KeyNames::Words, KeyNames::Auto] {
        name_keys(words);
        for written in ["ctrl+o", "shift+alt+ctrl+up", "alt+enter", "?", "esc"] {
            assert_eq!(Key::drawn_as(&key(written).caps()), Some(key(written)));
        }
    }
    assert_eq!(Key::drawn_as(&["↑↓".to_owned()]), None);
    for words in [KeyNames::Words, KeyNames::Auto] {
        name_keys(words);
        assert_eq!(key("shift+ctrl+up").spelled(), "Ctrl+Shift+Up");
    }
}
