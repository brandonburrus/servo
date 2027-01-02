use std::sync::atomic::{AtomicU64, Ordering};

use super::*;

fn press(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn ctrl(ch: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(ch), KeyModifiers::CONTROL)
}

/// A directory of its own for one test, cleared if an earlier run left it.
fn temporary() -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let path = std::env::temp_dir().join(format!(
        "servo-agent-tui-keybinds-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).unwrap();
    path
}

fn editor(home: &std::path::Path) -> Editor {
    let (keymap, _) = keymap_file::load(Some(home));
    Editor::open(Arc::new(keymap), Some(home.to_owned()), "", 40)
}

/// Move the cursor to the row for `action`, the way a person would: by searching for
/// it and taking the first row.
fn on(editor: &mut Editor, action: KeyAction) {
    let def = action.def();
    editor.key(&press(KeyCode::Char('/')));
    for ch in format!("{} {}", def.context.id(), def.id).chars() {
        editor.key(&press(KeyCode::Char(ch)));
    }
    assert_eq!(
        editor.selected().map(|def| def.action),
        Some(action),
        "the filter `{}` finds the row",
        editor.filter
    );
}

fn file(home: &std::path::Path) -> String {
    std::fs::read_to_string(home.join("keybinds.json")).unwrap_or_default()
}

fn keys_of(editor: &Editor, action: KeyAction) -> Vec<String> {
    editor
        .keymap
        .keys(action)
        .iter()
        .map(Key::to_string)
        .collect()
}

#[test]
fn the_screen_opens_on_every_action_in_the_order_of_the_table() {
    let home = temporary();
    let editor = editor(&home);
    let seen: Vec<KeyAction> = editor.visible().iter().map(|def| def.action).collect();
    let table: Vec<KeyAction> = DEFS.iter().map(|def| def.action).collect();
    assert_eq!(seen, table);
    assert_eq!(editor.mode(), Mode::Browse);
}

#[test]
fn typing_narrows_the_list_by_key_context_and_action_and_backspace_widens_it() {
    let home = temporary();
    let mut editor = editor(&home);
    let found = |editor: &Editor| -> Vec<&'static str> {
        editor.visible().iter().map(|def| def.id).collect()
    };
    editor.key(&press(KeyCode::Char('/')));
    for ch in "ctrl+o".chars() {
        editor.key(&press(KeyCode::Char(ch)));
    }
    assert_eq!(
        found(&editor),
        ["browse", "toggle"],
        "a key, as it is written"
    );

    editor.type_filter("");
    for _ in 0.."ctrl+o".len() {
        editor.key(&press(KeyCode::Backspace));
    }
    assert_eq!(
        editor.visible().len(),
        DEFS.len(),
        "an empty filter shows all"
    );

    editor.type_filter("Ctrl O");
    assert!(
        found(&editor).contains(&"browse"),
        "a key, as it is read: {:?}",
        found(&editor)
    );

    let mut symbols = self::editor(&home);
    symbols.key(&press(KeyCode::Char('/')));
    symbols.type_filter("⌃o");
    assert_eq!(
        found(&symbols),
        ["browse", "toggle"],
        "a key, as a Mac has it"
    );

    let mut by_words = self::editor(&home);
    by_words.key(&press(KeyCode::Char('/')));
    by_words.type_filter("approval deny");
    assert_eq!(found(&by_words), ["deny"], "every word has to be found");

    let mut nothing = self::editor(&home);
    nothing.key(&press(KeyCode::Char('/')));
    nothing.type_filter("zzz");
    assert!(nothing.visible().is_empty());
    assert_eq!(nothing.selected().map(|def| def.id), None);
}

#[test]
fn the_screen_can_be_opened_already_narrowed() {
    let home = temporary();
    let (keymap, _) = keymap_file::load(Some(&home));
    let editor = Editor::open(Arc::new(keymap), Some(home), "  scroll  ", 40);
    assert_eq!(editor.filter, "scroll");
    assert!(editor.visible().iter().all(|def| def.id.contains("scroll")));
}

#[test]
fn the_cursor_moves_wraps_and_pages_within_the_rows_that_match() {
    let home = temporary();
    let mut editor = editor(&home);
    editor.resize(14);
    assert_eq!(room(editor.band), 7);
    editor.key(&press(KeyCode::Up));
    assert_eq!(editor.picked, DEFS.len() - 1, "up from the top wraps");
    editor.key(&press(KeyCode::Down));
    assert_eq!(editor.picked, 0, "and down from the bottom");
    editor.key(&press(KeyCode::PageDown));
    assert_eq!(editor.picked, 6, "a box of rows, one of them the heading");
    editor.key(&press(KeyCode::End));
    assert_eq!(editor.picked, DEFS.len() - 1);
    editor.key(&press(KeyCode::Home));
    assert_eq!((editor.picked, editor.first), (0, 0));
}

#[test]
fn a_fixed_row_cannot_be_rebound_or_reset() {
    let home = temporary();
    let mut editor = editor(&home);
    on(&mut editor, KeyAction::Interrupt);
    editor.key(&press(KeyCode::Enter));
    assert_eq!(editor.mode(), Mode::Browse);
    assert!(editor.message().unwrap().0.contains("is fixed"));
    editor.key(&ctrl('r'));
    assert!(editor.message().unwrap().0.contains("is fixed"));
    assert_eq!(file(&home), "", "nothing was written");
}

/// The whole journey: find the row, ask to rebind it, press the key, and have
/// the keys the surface answers from change with the file.
#[test]
fn pressing_a_new_key_for_a_row_writes_it_and_changes_the_keys_in_force() {
    let home = temporary();
    let mut editor = editor(&home);
    on(&mut editor, KeyAction::Newline);
    editor.key(&press(KeyCode::Enter));
    assert_eq!(editor.mode(), Mode::Capture(KeyAction::Newline));
    assert!(
        editor
            .message()
            .unwrap()
            .0
            .contains("replacing Shift+Enter"),
        "{:?}",
        editor.message()
    );

    let outcome = editor.key(&KeyEvent::new(KeyCode::Char('j'), KeyModifiers::ALT));
    let Outcome::Changed(live) = outcome else {
        panic!("the key was taken: {outcome:?}");
    };
    assert_eq!(editor.mode(), Mode::Browse);
    assert_eq!(keys_of(&editor, KeyAction::Newline), ["alt+j"]);
    assert_eq!(
        live.focus(&KeyEvent::new(KeyCode::Char('j'), KeyModifiers::ALT)),
        Some(KeyAction::Newline),
        "the keys in force are the file's"
    );
    assert_eq!(live.focus(&press(KeyCode::Enter)), Some(KeyAction::Submit));
    assert!(file(&home).contains("alt+j"), "{}", file(&home));
    assert!(
        editor
            .message()
            .unwrap()
            .0
            .contains(&format!("New line is now {}+J", crate::keymap::ALT))
    );

    // And the file is what a new session would start from.
    let (restarted, warnings) = keymap_file::load(Some(&home));
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(
        restarted.keys(KeyAction::Newline),
        live.keys(KeyAction::Newline)
    );
}

#[test]
fn escape_stops_waiting_for_a_key_and_changes_nothing() {
    let home = temporary();
    let mut editor = editor(&home);
    on(&mut editor, KeyAction::Newline);
    editor.key(&press(KeyCode::Enter));
    editor.key(&press(KeyCode::Esc));
    assert_eq!(editor.mode(), Mode::Browse);
    assert_eq!(file(&home), "");
    // A modifier going down alone is not the key, and the wait goes on.
    editor.key(&press(KeyCode::Enter));
    editor.key(&KeyEvent::new(
        KeyCode::Modifier(crossterm::event::ModifierKeyCode::LeftControl),
        KeyModifiers::NONE,
    ));
    assert_eq!(editor.mode(), Mode::Capture(KeyAction::Newline));
}

#[test]
fn a_key_that_cannot_be_given_is_refused_and_the_wait_goes_on() {
    let home = temporary();
    let mut editor = editor(&home);
    on(&mut editor, KeyAction::Newline);
    editor.key(&press(KeyCode::Enter));
    for (key, said) in [
        (press(KeyCode::Char('x')), "types a character"),
        (press(KeyCode::F(15)), "cannot be bound"),
    ] {
        assert!(matches!(editor.key(&key), Outcome::Stay));
        assert_eq!(editor.mode(), Mode::Capture(KeyAction::Newline));
        assert!(editor.message().unwrap().0.contains(said), "{said}");
    }
    assert_eq!(file(&home), "");
    editor.key(&ctrl('c'));
    assert_eq!(editor.mode(), Mode::Browse, "Ctrl+C leaves the wait");
}

#[test]
fn the_key_a_row_already_has_is_not_a_change() {
    let home = temporary();
    let mut editor = editor(&home);
    on(&mut editor, KeyAction::Newline);
    editor.key(&press(KeyCode::Enter));
    editor.key(&KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT));
    assert_eq!(editor.mode(), Mode::Browse);
    assert!(editor.message().unwrap().0.contains("already runs"));
    assert_eq!(file(&home), "");
}

#[test]
fn a_key_another_action_runs_is_asked_about_and_kept_on_escape() {
    let home = temporary();
    let mut editor = editor(&home);
    on(&mut editor, KeyAction::CursorLeft);
    editor.key(&press(KeyCode::Enter));
    editor.key(&ctrl('b'));
    assert!(matches!(
        editor.mode(),
        Mode::Confirm {
            action: KeyAction::CursorLeft,
            holder: KeyAction::PageUp,
            ..
        }
    ));
    let said = editor.message().unwrap().0;
    assert!(
        said.contains("Ctrl+B already runs Page up") && said.contains("Page up keeps PageUp"),
        "{said}"
    );
    editor.key(&press(KeyCode::Esc));
    assert_eq!(editor.mode(), Mode::Browse);
    assert_eq!(file(&home), "", "nothing moved");
    assert_eq!(keys_of(&editor, KeyAction::PageUp), ["pageup", "ctrl+b"]);
}

#[test]
fn confirming_moves_only_that_key_and_writes_both_actions() {
    let home = temporary();
    let mut editor = editor(&home);
    on(&mut editor, KeyAction::CursorLeft);
    editor.key(&press(KeyCode::Enter));
    editor.key(&ctrl('b'));
    let outcome = editor.key(&press(KeyCode::Enter));
    let Outcome::Changed(live) = outcome else {
        panic!("the move was confirmed: {outcome:?}");
    };
    assert_eq!(keys_of(&editor, KeyAction::CursorLeft), ["ctrl+b"]);
    assert_eq!(keys_of(&editor, KeyAction::PageUp), ["pageup"]);
    assert_eq!(
        live.focus(&ctrl('b')),
        Some(KeyAction::CursorLeft),
        "the key runs the action it was moved to"
    );
    let (restarted, warnings) = keymap_file::load(Some(&home));
    assert!(
        warnings.is_empty(),
        "no conflict is left to warn about: {warnings:?}"
    );
    assert_eq!(
        restarted.keys(KeyAction::PageUp),
        live.keys(KeyAction::PageUp)
    );
}

#[test]
fn an_action_that_loses_its_only_key_is_told_so_and_left_with_none() {
    let home = temporary();
    let mut editor = editor(&home);
    on(&mut editor, KeyAction::Newline);
    editor.key(&press(KeyCode::Enter));
    editor.key(&ctrl('p'));
    let said = editor.message().unwrap().0;
    assert!(
        said.contains("Next permission mode will have no key"),
        "{said}"
    );
    editor.key(&press(KeyCode::Enter));
    assert!(editor.keymap.keys(KeyAction::CyclePermissions).is_empty());
    assert!(file(&home).contains("[]"), "{}", file(&home));
}

#[test]
fn reset_puts_a_row_back_on_its_own_keys_and_drops_its_entry() {
    let home = temporary();
    let mut editor = editor(&home);
    on(&mut editor, KeyAction::Newline);
    editor.key(&ctrl('r'));
    assert!(
        editor
            .message()
            .unwrap()
            .0
            .contains("already on its own keys")
    );

    editor.key(&press(KeyCode::Enter));
    editor.key(&KeyEvent::new(KeyCode::Char('j'), KeyModifiers::ALT));
    assert_eq!(keys_of(&editor, KeyAction::Newline), ["alt+j"]);
    let outcome = editor.key(&ctrl('r'));
    assert!(matches!(outcome, Outcome::Changed(_)), "{outcome:?}");
    assert_eq!(keys_of(&editor, KeyAction::Newline), ["shift+enter"]);
    assert!(!file(&home).contains("newline"), "{}", file(&home));
}

#[test]
fn reset_does_not_take_a_default_back_from_the_action_that_has_it_now() {
    let home = temporary();
    std::fs::write(
        home.join("keybinds.json"),
        r#"{ "prompt": { "newline": "ctrl+g" }, "transcript": { "top": "shift+enter" } }"#,
    )
    .unwrap();
    let mut editor = editor(&home);
    on(&mut editor, KeyAction::Newline);
    let before = file(&home);
    editor.key(&ctrl('r'));
    let said = editor.message().unwrap();
    assert!(
        said.0.contains("Shift+Enter is held by Jump to top"),
        "{}",
        said.0
    );
    assert_eq!(said.1, Role::Warn);
    assert_eq!(file(&home), before);
}

#[test]
fn a_broken_file_is_left_alone_and_the_screen_says_why() {
    let home = temporary();
    std::fs::write(home.join("keybinds.json"), "{ nope").unwrap();
    let mut editor = editor(&home);
    on(&mut editor, KeyAction::Newline);
    editor.key(&press(KeyCode::Enter));
    let outcome = editor.key(&KeyEvent::new(KeyCode::Char('j'), KeyModifiers::ALT));
    assert!(matches!(outcome, Outcome::Stay));
    let said = editor.message().unwrap();
    assert!(said.0.contains("not valid JSONC"), "{}", said.0);
    assert_eq!(said.1, Role::Warn);
    assert_eq!(file(&home), "{ nope");
    assert_eq!(keys_of(&editor, KeyAction::Newline), ["shift+enter"]);
}

#[test]
fn with_no_home_there_is_nowhere_to_keep_a_change() {
    let (keymap, _) = keymap_file::load(None);
    let mut editor = Editor::open(Arc::new(keymap), None, "", 40);
    on(&mut editor, KeyAction::Newline);
    editor.key(&press(KeyCode::Enter));
    let outcome = editor.key(&KeyEvent::new(KeyCode::Char('j'), KeyModifiers::ALT));
    assert!(matches!(outcome, Outcome::Stay));
    assert!(editor.message().unwrap().0.contains("no home directory"));
}

#[test]
fn escape_and_ctrl_c_close_the_screen() {
    let home = temporary();
    for event in [press(KeyCode::Esc), ctrl('c')] {
        let mut editor = editor(&home);
        assert!(matches!(editor.key(&event), Outcome::Close));
    }
}

#[test]
fn a_chord_the_file_cannot_spell_is_refused_not_written_as_another_key() {
    let home = temporary();
    let mut editor = editor(&home);
    on(&mut editor, KeyAction::SubmitAlternate);
    editor.key(&press(KeyCode::Enter));
    // Super+Enter would be written as `enter`, which `submit` already runs.
    let outcome = editor.key(&KeyEvent::new(KeyCode::Enter, KeyModifiers::SUPER));
    assert!(matches!(outcome, Outcome::Stay));
    assert_eq!(editor.mode(), Mode::Capture(KeyAction::SubmitAlternate));
    assert!(editor.message().unwrap().0.contains("cannot be bound"));
    assert_eq!(file(&home), "");

    let mut picker = self::editor(&home);
    on(&mut picker, KeyAction::PickerPrevious);
    picker.key(&press(KeyCode::Enter));
    picker.key(&press(KeyCode::Char('j')));
    assert!(matches!(picker.mode(), Mode::Confirm { .. }));
}

/// A key held down repeats, and a repeat must not answer the question the press
/// before it asked: holding Enter on a row would otherwise start a rebind, take
/// `submit`'s key, and confirm the move before a hand was lifted.
#[test]
fn a_repeat_does_not_answer_while_the_screen_waits_for_a_key() {
    let home = temporary();
    let mut editor = editor(&home);
    on(&mut editor, KeyAction::SubmitAlternate);
    editor.key(&press(KeyCode::Enter));
    let repeat = KeyEvent::new_with_kind(
        KeyCode::Enter,
        KeyModifiers::NONE,
        crossterm::event::KeyEventKind::Repeat,
    );
    assert!(matches!(editor.key(&repeat), Outcome::Stay));
    assert_eq!(editor.mode(), Mode::Capture(KeyAction::SubmitAlternate));
    // A press of the same key is the key.
    editor.key(&press(KeyCode::Enter));
    assert!(matches!(editor.mode(), Mode::Confirm { .. }));
    assert!(matches!(editor.key(&repeat), Outcome::Stay));
    assert!(
        matches!(editor.mode(), Mode::Confirm { .. }),
        "still asking"
    );
    assert_eq!(file(&home), "");

    // Browsing takes a repeat: a held Backspace is how a filter is cleared.
    let mut browsing = self::editor(&home);
    browsing.key(&press(KeyCode::Char('/')));
    browsing.type_filter("abc");
    let backspace = KeyEvent::new_with_kind(
        KeyCode::Backspace,
        KeyModifiers::NONE,
        crossterm::event::KeyEventKind::Repeat,
    );
    browsing.key(&backspace);
    assert_eq!(browsing.filter, "ab");
}

#[test]
fn text_pasted_while_waiting_for_a_key_is_not_a_filter() {
    let home = temporary();
    let mut editor = editor(&home);
    on(&mut editor, KeyAction::Newline);
    let before = editor.filter.clone();
    editor.key(&press(KeyCode::Enter));
    editor.type_filter("pasted");
    assert_eq!(editor.filter, before);
}

/// Keys are green key caps, while the `+` and comma between them keep the
/// plain prose ink.
#[test]
fn key_caps_are_green_and_separators_stay_plain() {
    let palette = Palette::new(servo_agent_plugin_sdk::palette::Theme::dark(), true, false);
    let keys = [
        Key::parse("ctrl+enter").unwrap(),
        Key::parse("pageup").unwrap(),
    ];
    let spans = key_spans(&keys, 40, &palette);
    let found = |text: &str| {
        spans
            .iter()
            .find(|span| span.content == text)
            .unwrap_or_else(|| panic!("no span {text:?}: {spans:#?}"))
    };
    assert_eq!(found("Ctrl").style, palette.style(Role::Key));
    assert_eq!(found("Enter").style, palette.style(Role::Key));
    assert_eq!(found("PageUp").style, palette.style(Role::Key));
    assert_eq!(found("+").style, palette.style(Role::Prose));
    assert_eq!(found(", ").style, palette.style(Role::Prose));
    let arrow = key_spans(&keys, 4, &palette);
    assert_eq!(
        arrow.last().unwrap().style,
        palette.style(Role::Prose),
        "a cut key ends in the plain ellipsis: {arrow:#?}"
    );
}

#[test]
fn a_long_filter_gives_up_its_front_and_keeps_what_the_caret_is_after() {
    assert_eq!(tail_fit("short", 10), "short");
    assert_eq!(tail_fit("a longer filter", 8), "… filter");
    // A wide character takes two cells, and the mark one.
    assert_eq!(tail_fit("日本語のラベル", 6), "…ベル");
    for room in 0..12 {
        let kept = tail_fit("日本語 and the rest", room);
        assert!(
            room == 0 || list::cells(&kept) <= room,
            "{room}: {kept:?} takes {} cells",
            list::cells(&kept)
        );
    }
}

#[test]
fn the_wheel_moves_the_cursor_while_browsing_only() {
    let home = temporary();
    let mut open = editor(&home);
    open.wheel(false);
    assert_eq!(open.picked, 0, "no wrap to the last row");
    open.wheel(true);
    assert_eq!(open.picked, 1);
    open.key(&press(KeyCode::Enter));
    assert_ne!(open.mode(), Mode::Browse, "waiting for a key");
    open.wheel(true);
    assert_eq!(open.picked, 1, "the row asked about stays");
}

/// The vim keys have no rows, so the screen says where they are, until it has
/// something to say of its own.
#[test]
fn vim_editing_is_said_to_be_on_and_its_keys_not_to_be_listed() {
    let home = temporary();
    assert!(editor(&home).message().is_none());
    let mut editor = editor(&home).with_vim(true);
    assert_eq!(
        editor.message().unwrap().0,
        "Vim editing is on. Its keys are fixed and not listed."
    );
    on(&mut editor, KeyAction::Interrupt);
    editor.key(&press(KeyCode::Enter));
    assert!(editor.message().unwrap().0.contains("is fixed"));
}

/// The keys that scroll the transcript move the cursor through the rows by a
/// line, half a box, a box, and to either end.
#[test]
fn the_transcripts_scroll_keys_move_through_the_rows() {
    let home = temporary();
    let mut editor = editor(&home);
    editor.resize(17);
    let room = room(editor.band);
    editor.key(&ctrl('f'));
    let page = editor.picked;
    assert!(page > 1 && page <= room, "{page} of {room}");
    editor.key(&ctrl('b'));
    assert_eq!(editor.picked, 0);
    editor.key(&ctrl('d'));
    let half = editor.picked;
    assert!(half >= 1 && half < page, "{half} of {page}");
    editor.key(&ctrl('u'));
    assert_eq!(editor.picked, 0);
    let held = KeyModifiers::CONTROL | KeyModifiers::SHIFT;
    editor.key(&KeyEvent::new(KeyCode::Down, held));
    assert_eq!(editor.picked, 1);
    editor.key(&KeyEvent::new(KeyCode::End, KeyModifiers::CONTROL));
    assert_eq!(editor.picked, DEFS.len() - 1);
    editor.key(&KeyEvent::new(KeyCode::Home, KeyModifiers::CONTROL));
    assert_eq!(editor.picked, 0);
}

/// The list has the keyboard until `/`, so a letter moves in it or does nothing.
#[test]
fn letters_move_in_the_list_and_are_text_only_in_a_search() {
    let home = temporary();
    let mut editor = editor(&home);
    for ch in "jjkx".chars() {
        editor.key(&press(KeyCode::Char(ch)));
    }
    editor.type_filter("pasted");
    editor.key(&press(KeyCode::Backspace));
    assert_eq!((editor.picked, editor.filter.as_str()), (1, ""));
    assert!(!editor.searching());

    editor.key(&press(KeyCode::Char('/')));
    for ch in "j/k".chars() {
        editor.key(&press(KeyCode::Char(ch)));
    }
    assert_eq!(editor.filter, "j/k");
}

#[test]
fn leaving_a_search_goes_back_to_the_list_on_the_row_that_was_found() {
    for leave in [press(KeyCode::Esc), ctrl('c')] {
        let home = temporary();
        let mut editor = editor(&home);
        on(&mut editor, KeyAction::AgentsStop);
        assert!(matches!(editor.key(&leave), Outcome::Stay));
        assert!(!editor.searching());
        assert_eq!(editor.visible().len(), DEFS.len());
        assert_eq!(
            editor.selected().map(|def| def.action),
            Some(KeyAction::AgentsStop)
        );
        let first = editor.first_line(&editor.lines(editor.band), room(editor.band));
        assert!(first > 0, "the list is scrolled to it");
        assert!(matches!(editor.key(&leave), Outcome::Close));
    }

    let home = temporary();
    let mut nothing = editor(&home);
    nothing.key(&press(KeyCode::Char('/')));
    nothing.type_filter("zzz");
    nothing.key(&press(KeyCode::Esc));
    assert_eq!(nothing.picked, 0);
}

/// A context whose actions were not together in the table would be listed twice.
#[test]
fn each_context_is_one_heading_over_its_own_actions() {
    let home = temporary();
    let editor = editor(&home);
    let mut titles = Vec::new();
    for line in editor.lines(AIRY) {
        match line {
            Drawn::Heading(context) => titles.push(context.title()),
            Drawn::Action(_, def) => assert_eq!(Some(&def.context.title()), titles.last()),
            Drawn::Blank => {}
        }
    }
    let mut once = titles.clone();
    once.sort_unstable();
    once.dedup();
    assert_eq!(once.len(), titles.len(), "{titles:?}");
}

/// Wherever the cursor goes, its row is drawn, and the first of a context is under its
/// heading.
#[test]
fn the_cursor_is_always_among_the_lines_that_are_drawn() {
    let home = temporary();
    let mut editor = editor(&home);
    for height in [8, 9, 14, 16, 17, 24] {
        editor.resize(height);
        let room = room(editor.band);
        for key in [KeyCode::Down, KeyCode::Up] {
            for _ in 0..DEFS.len() {
                editor.key(&press(key));
                let lines = editor.lines(editor.band);
                let drawn = &lines[editor.first..(editor.first + room).min(lines.len())];
                let at = drawn
                    .iter()
                    .position(|line| matches!(line, Drawn::Action(at, _) if *at == editor.picked));
                assert!(at.is_some(), "{height}: row {} is drawn", editor.picked);
            }
        }
        if room > 1 {
            assert_eq!(editor.first, 0, "{height}: and the first heading is back");
        }
    }
}

#[test]
fn a_click_selects_a_key_then_rebinds_it() {
    let home = temporary();
    let mut editor = editor(&home);
    let clicks = |editor: &mut Editor, words: &str| {
        let backend = ratatui::backend::TestBackend::new(100, 40);
        let mut terminal = ratatui::Terminal::new(backend).expect("a backend");
        let palette = servo_agent_plugin_sdk::palette::Palette::default();
        terminal
            .draw(|frame| {
                draw(frame, frame.area(), editor, &palette);
            })
            .expect("it draws");
        let screen = terminal.backend().to_string();
        let rows: Vec<String> = screen.lines().map(|row| row.replace('"', "")).collect();
        let (x, y) = crate::app::clicking::tests::place(&rows, words);
        editor.click(x, y)
    };
    assert_eq!(clicks(&mut editor, "Delete word"), Clicked::Moved);
    let selected = editor.selected().map(|def| def.action);
    assert_eq!(selected, Some(KeyAction::DeleteWord));
    assert_eq!(
        clicks(&mut editor, "Delete word"),
        Clicked::code(KeyCode::Enter)
    );
    editor.key(&press(KeyCode::Enter));
    assert_eq!(editor.mode(), Mode::Capture(KeyAction::DeleteWord));
    // Any key is the new one, so a click is none.
    assert_eq!(clicks(&mut editor, "/ to search"), Clicked::Missed);
}
