use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::*;
use crate::app::Block;
use crate::history::History;

const PNG: &[u8] = b"\x89PNG\r\n\x1a\nthe rest of it";

fn png(name: &str) -> Attachment {
    Attachment::new(name, PNG.to_vec())
}

fn app() -> App {
    App::new("m".to_owned(), History::at(None))
}

fn presses(app: &mut App, code: KeyCode, held: KeyModifiers) -> Action {
    app.key(KeyEvent::new(code, held))
}

fn enters(app: &mut App) -> Action {
    presses(app, KeyCode::Enter, KeyModifiers::NONE)
}

fn types(app: &mut App, text: &str) {
    for ch in text.chars() {
        presses(app, KeyCode::Char(ch), KeyModifiers::NONE);
    }
}

/// Press the key that reads the clipboard, and answer what is to be read for it.
fn clipboard(app: &mut App) -> Vec<ReadId> {
    presses(app, KeyCode::Char('v'), KeyModifiers::CONTROL);
    app.take_reads().into_iter().map(|(read, _)| read).collect()
}

fn warnings(app: &App) -> Vec<String> {
    let said = app.blocks.iter().filter_map(|block| match block {
        Block::Warning { message, .. } => Some(message.clone()),
        _ => None,
    });
    said.collect()
}

#[test]
fn the_image_takes_the_place_that_was_held_for_it_while_typing_goes_on() {
    let mut app = app();
    types(&mut app, "look at ");
    let reads = clipboard(&mut app);
    assert_eq!(app.input.text(), "look at [Reading the clipboard] ");
    types(&mut app, "now");
    assert_eq!(clipboard(&mut app), [], "one is being read");
    app.read_came(reads[0], Read::Files(vec![png("pasted-1.png")]));
    assert_eq!(app.input.text(), "look at [Image: pasted-1.png] now");
    assert_eq!(app.input.cursor(), app.input.text().len());
    assert_eq!(app.input.draft().words(), "look at now");
}

#[test]
fn a_refusal_takes_the_place_away_and_keeps_the_line() {
    let mut app = app();
    types(&mut app, "look");
    let read = clipboard(&mut app)[0];
    assert_eq!(enters(&mut app), Action::None);
    let why = Warning::new("The clipboard holds no image", "copy one");
    assert_eq!(app.read_came(read, Read::Refused(why)), Action::None);
    assert_eq!(app.input.text(), "look");
    assert_eq!(warnings(&app), ["The clipboard holds no image"]);
}

#[test]
fn enter_waits_for_the_image_unless_the_line_was_changed_since() {
    for changed in [false, true] {
        let mut app = app();
        types(&mut app, "look ");
        let read = clipboard(&mut app)[0];
        assert_eq!(enters(&mut app), Action::None);
        if changed {
            types(&mut app, "x");
        }
        let came = app.read_came(read, Read::Files(vec![png("a.png")]));
        match changed {
            true => assert_eq!(
                (came, app.input.text()),
                (Action::None, "look [Image: a.png] x")
            ),
            false => assert_eq!(came, Action::Send("look [Image: a.png] ".to_owned())),
        }
    }
}

/// The editor is given the line with its labels, so it waits as well.
#[test]
fn the_editor_waits_for_the_image() {
    let mut app = app();
    let read = clipboard(&mut app)[0];
    let edits = presses(&mut app, KeyCode::Char('e'), KeyModifiers::CONTROL);
    assert_eq!(edits, Action::None);
    let came = app.read_came(read, Read::Files(vec![png("a.png")]));
    assert_eq!(came, Action::Edit);
}

#[test]
fn a_place_that_is_deleted_or_cleared_is_not_read_for_any_more() {
    for deletes in [true, false] {
        let mut app = app();
        let read = clipboard(&mut app)[0];
        match deletes {
            true => presses(&mut app, KeyCode::Backspace, KeyModifiers::NONE),
            false => presses(&mut app, KeyCode::Char('c'), KeyModifiers::CONTROL),
        };
        assert!(app.input.text().is_empty());
        app.take_reads();
        assert!(!app.wants(read));
        app.read_came(read, Read::Files(vec![png("a.png")]));
        assert!(app.input.text().is_empty());
    }
}

/// Undoing goes back over what was typed, and neither brings the place back nor loses the
/// image.
#[test]
fn an_undo_finds_the_image_where_its_place_was() {
    let mut app = app();
    app.edit_as(servo_agent_plugin_sdk::EditingMode::Vim);
    types(&mut app, "one ");
    presses(&mut app, KeyCode::Esc, KeyModifiers::NONE);
    types(&mut app, "A");
    let read = clipboard(&mut app)[0];
    types(&mut app, "two");
    presses(&mut app, KeyCode::Esc, KeyModifiers::NONE);
    types(&mut app, "0ithree ");
    presses(&mut app, KeyCode::Esc, KeyModifiers::NONE);
    app.read_came(read, Read::Files(vec![png("a.png")]));
    let whole = "three one [Image: a.png] two";
    assert_eq!(app.input.text(), whole);
    types(&mut app, "u");
    assert_eq!(app.input.text(), "one [Image: a.png] two");
    assert_eq!(app.input.draft().attachments(), [png("a.png")]);
    types(&mut app, "u");
    assert_eq!(app.input.text(), "one ");
    presses(&mut app, KeyCode::Char('r'), KeyModifiers::CONTROL);
    presses(&mut app, KeyCode::Char('r'), KeyModifiers::CONTROL);
    assert_eq!(app.input.text(), whole);
    assert_eq!(app.input.draft().attachments(), [png("a.png")]);
}

#[test]
fn a_paste_that_names_files_gives_way_to_them_and_any_other_stays() {
    let mut app = app();
    app.paste("/one.png /two.png");
    let reads = app.take_reads();
    assert_eq!(app.input.text(), "/one.png /two.png");
    app.read_came(
        reads[0].0,
        Read::Files(vec![png("one.png"), png("two.png")]),
    );
    assert_eq!(app.input.text(), "[Image: one.png] [Image: two.png] ");
    app.input.clear();

    app.paste("/src/main.rs");
    let read = app.take_reads()[0].0;
    app.read_came(read, Read::Nothing);
    assert_eq!(app.input.text(), "/src/main.rs");
    assert!(warnings(&app).is_empty());
    app.input.clear();

    app.paste("only words");
    assert!(app.take_reads().is_empty());
    assert_eq!(enters(&mut app), Action::Send("only words".to_owned()));
}

/// What was typed into the path makes it something else than the file.
#[test]
fn a_paste_that_was_typed_into_stays_text() {
    let mut app = app();
    app.paste("/one.png");
    let read = app.take_reads()[0].0;
    presses(&mut app, KeyCode::Left, KeyModifiers::NONE);
    types(&mut app, "x");
    app.take_reads();
    app.read_came(read, Read::Files(vec![png("one.png")]));
    assert_eq!(app.input.text(), "/one.pnxg");
}

#[test]
fn a_line_that_is_full_refuses_the_next_file() {
    let large = |fill: u8| {
        let mut bytes = vec![fill; servo_agent_plugin_sdk::MAX_ATTACHMENT_BYTES];
        bytes[..PNG.len()].copy_from_slice(PNG);
        Attachment::new(&format!("{fill}.png"), bytes)
    };
    let mut app = app();
    (1..=4).for_each(|fill| app.input.attach(large(fill)));
    app.paste("/five.png");
    let read = app.take_reads()[0].0;
    app.read_came(read, Read::Files(vec![large(5)]));
    assert!(app.input.text().ends_with("/five.png"), "it stays text");
    assert_eq!(
        warnings(&app),
        ["5.png would put this line over 128 MiB of files"]
    );
}

/// Before there is a session only what is no file at all can be told. The rest is looked at
/// again when it opened.
#[test]
fn what_is_pasted_before_a_session_is_probed_once_and_read_later() {
    let mut app = app();
    app.paste("/one.png");
    clipboard_only(&mut app);
    assert_eq!(app.take_probes().len(), 1);
    assert!(app.take_probes().is_empty());
    assert_eq!(app.take_reads().len(), 2);
}

fn clipboard_only(app: &mut App) {
    presses(app, KeyCode::Char('v'), KeyModifiers::CONTROL);
}

/// The clipboard was read for the session that was on screen, and the key was pressed there.
#[test]
fn another_session_stops_the_clipboard_and_the_key_that_waited() {
    let mut app = app();
    types(&mut app, "look");
    let read = clipboard(&mut app)[0];
    enters(&mut app);
    app.stop_reading();
    let mut next = self::app();
    next.take_over(&mut app);
    assert_eq!(next.input.text(), "look");
    assert!(!next.wants(read));
}
