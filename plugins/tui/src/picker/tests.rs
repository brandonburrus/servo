use super::*;

fn palette() -> &'static Palette {
    static ONCE: std::sync::OnceLock<Palette> = std::sync::OnceLock::new();
    ONCE.get_or_init(|| Palette::new(servo_agent_sdk::palette::Theme::dark(), true, false))
}

/// A list opens with the cursor where it is told to, scrolled into view, and a
/// row past the end is the last row rather than nothing.
#[test]
fn a_list_opens_on_the_row_it_is_told_to() {
    let at = |row| Picker::new("Pick", sessions(12), 5).at(row);
    assert_eq!(at(0).picked(), Some(0));
    let late = at(9);
    assert_eq!(late.picked(), Some(9));
    assert!(
        (late.window.first..late.window.first + 5).contains(&9),
        "row 9 is inside the five rows shown: first is {}",
        late.window.first
    );
    assert_eq!(at(99).picked(), Some(11), "past the end is the last row");
    assert_eq!(
        Picker::new("Pick", Vec::new(), 5).at(3).picked(),
        None,
        "an empty list has no row to be on"
    );
}

/// A list the shape `/resume` hands the box: a label, what the row is known by,
/// and a session id in the trailing column.
fn sessions(count: usize) -> Vec<PickItem> {
    (0..count)
        .map(|at| {
            PickItem::new(format!("session {at} with a label long enough to be cut"))
                .with_detail("Mar 2 · claude-sonnet-5".to_owned())
                .with_trailing(format!("01JQ7ZK4X2M9V1T3B6C8D{at:04}"))
        })
        .collect()
}

const DEFAULT_KEYS: &str = "\u{2191}\u{2193} choose \u{b7} Enter select \u{b7} Esc cancel";

/// The edge teaches the keys the box answers to, so it reads the keymap: the
/// defaults are the line it has always carried, and a moved key is named.
#[test]
fn the_edge_names_the_keys_the_box_answers_to() {
    assert_eq!(keys_line(&Keymap::default(), false), DEFAULT_KEYS);

    let mut keys = Keymap::default_keys();
    keys[KeyAction::PickerNext as usize] = vec![crate::keymap::Key::parse("ctrl+n").unwrap()];
    keys[KeyAction::PickerPrevious as usize] = vec![crate::keymap::Key::parse("ctrl+p").unwrap()];
    assert_eq!(
        keys_line(&Keymap::from_keys(keys), false),
        "Ctrl+P/Ctrl+N choose \u{b7} Enter select \u{b7} Esc cancel",
        "no arrow is bound, so the keys are named"
    );
}

/// The box is one width. Every edge and every row is exactly the box's, so a
/// corner cannot land inside the rows' own edge and read as a second border.
#[test]
fn every_edge_and_every_row_is_the_boxes_own_width() {
    let open = Picker::new("Resume which session?", sessions(41), 10);
    for width in 8..=200 {
        assert_eq!(
            top(width, &open, DEFAULT_KEYS, palette()).width(),
            width,
            "top at {width}"
        );
        assert_eq!(
            bottom(width, open.range(0, 9), palette()).width(),
            width,
            "bottom at {width}"
        );
        assert_eq!(
            bottom(width, None, palette()).width(),
            width,
            "short bottom at {width}"
        );
        for (at, row) in open.rows.iter().enumerate() {
            assert_eq!(
                line(width, row, at == 0, palette()).width(),
                width,
                "row at {width}"
            );
        }
    }
}

/// The box is centred in the band it covers rather than hung from its top: the
/// same list in a tall band sits halfway down it, and a band too short for the
/// box is filled by it and centred as far as there is room to centre.
#[test]
fn the_box_is_centred_in_the_band_it_covers() {
    let open = Picker::new("Resume which session?", sessions(3), 10);
    let drawn = boxed(Rect::new(10, 4, 80, 30), &open);
    assert_eq!(drawn.width, 80, "a list this wide takes the band's width");
    assert_eq!(drawn.height, 5, "three rows between two edges");
    assert_eq!(drawn.y, 4 + (30 - 5) / 2, "halfway down the band");
    assert_eq!(drawn.x, 10);
    let short = boxed(Rect::new(0, 2, 40, 3), &open);
    assert_eq!(short.y, 2, "a band with no room to spare starts at its own");
    assert_eq!(short.height, 3);
}

/// A question longer than its rows is what a person is answering, so the box is
/// wide enough for all of it.
#[test]
fn a_title_wider_than_every_row_is_drawn_whole() {
    let title = "Remove worktree agents/mechanical-dragon-7d2?";
    let rows = vec![PickItem::new("Keep"), PickItem::new("Remove")];
    let open = Picker::new(title, rows, 10);
    let drawn = boxed(Rect::new(0, 0, 80, 30), &open);
    let edge = top(drawn.width as usize, &open, "", palette()).to_string();
    assert!(edge.contains(title), "{edge}");
}

/// A frame shorter than the room the terminal last reported draws a pulled-up
/// window rather than a cut one, so the row the cursor is on is never the row
/// that falls off — the case a resize leaves behind for one frame.
#[test]
fn a_short_frame_pulls_the_window_up_rather_than_cutting_the_cursor() {
    let mut open = Picker::new("Resume which session?", sessions(41), 10);
    // The list wraps, so the last row is one short of a full lap.
    for _ in 0..40 {
        open.step(true);
    }
    let shown = open.shown(3);
    let rows: Vec<usize> = shown.iter().map(|(index, _)| *index).collect();
    assert_eq!(rows, vec![38, 39, 40]);
    assert_eq!(open.range(38, 40).as_deref(), Some("39–41 of 41"));
}

/// A row's trailing column gives up its cells before the label does, and both
/// ends of an id survive the cut.
#[test]
fn the_trailing_column_gives_way_before_the_label() {
    let row = PickItem::new("fix the flaky retry budget".to_owned())
        .with_trailing("01JQ7ZK4X2M9V1T3B6C8D0F4GH".to_owned());
    let drawn: String = line(40, &row, false, palette())
        .spans
        .iter()
        .map(|span| span.content.clone())
        .collect();
    // The label is cut from its end and the id from its middle: what an id is
    // known by is both of its ends.
    assert!(drawn.contains("fix the flaky retry b…"), "{drawn}");
    assert!(drawn.contains("01JQ7Z…0F4GH"), "{drawn}");
}

/// The wheel stops at the ends a key would wrap past.
#[test]
fn a_list_has_no_row_past_either_end() {
    let open = Picker::new("Pick", sessions(3), 5);
    assert!(!open.has_row(false));
    assert!(open.has_row(true));
    let last = Picker::new("Pick", sessions(3), 5).at(2);
    assert!(last.has_row(false));
    assert!(!last.has_row(true));
    assert!(!Picker::new("Pick", Vec::new(), 5).has_row(true));
}
