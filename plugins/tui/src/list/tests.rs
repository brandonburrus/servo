use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::Span;
use servo_agent_plugin_sdk::palette::{Palette, Role, Theme};

use super::{cells, fit, fit_at_word, mid, naming, row, select};
use crate::palette_style::PaletteStyle;

/// The room a row has is in cells, and a wide label spends two of them per
/// character: a cut counted in characters pushed the row's right edge off the
/// box by one cell for every wide character it kept.
#[test]
fn a_cut_row_fits_the_room_it_was_given() {
    let label = "日本語のラベルはとても長い";
    for room in 1..=cells(label) {
        let cut = fit(label, room);
        assert!(
            cells(&cut) <= room,
            "fit({room}) kept {} cells: {cut:?}",
            cells(&cut)
        );
    }
}

/// The same arithmetic in the middle: both ends are measured in cells, not in
/// characters, and the two never meet at a wide character's expense.
#[test]
fn a_middled_row_fits_the_room_it_was_given() {
    let id = "日本01M9R629G4SAM434V6H5BPR7PB日本";
    for room in 1..=cells(id) {
        let cut = mid(id, room);
        assert!(
            cells(&cut) <= room,
            "mid({room}) kept {} cells: {cut:?}",
            cells(&cut)
        );
    }
}

/// Nothing to cut is nothing to change, and a narrow label behaves as it
/// always did.
#[test]
fn a_narrow_row_is_cut_where_it_used_to_be() {
    assert_eq!(fit("reference", 20), "reference");
    assert_eq!(fit("reference", 5), "refe…");
    assert_eq!(mid("01M9R629G4SAM434V6H5BPR7PB", 9), "01M9…R7PB");
}

#[test]
fn a_cut_at_a_word_never_leaves_half_a_word_or_a_dangling_comma() {
    let text = "Use this when analyzing, aggregating, summarizing, or plotting data in any format";
    assert_eq!(
        fit_at_word(text, 40),
        "Use this when analyzing, aggregating…"
    );
    assert_eq!(fit_at_word(text, 33), "Use this when analyzing…");
}

#[test]
fn a_single_long_word_is_cut_where_it_is() {
    let cut = fit_at_word(&"x".repeat(200), 20);
    assert_eq!(cut, format!("{}…", "x".repeat(19)));
    let early = fit_at_word(&format!("a {}", "b".repeat(100)), 20);
    assert_eq!(
        early,
        format!("a {}…", "b".repeat(17)),
        "a short first word is not all that is kept"
    );
}

/// The name of a workflow has its color in a title, also when the title was cut inside it.
#[test]
fn a_title_colors_the_workflow_that_it_begins_with() {
    let palette = Palette::default();
    let prose = palette.style(Role::Prose);
    let named = |title: &str| {
        let spans = naming(title, Some("Fix Tests"), prose, &palette);
        let parts = spans.into_iter();
        let parts = parts.map(|span| (span.content.into_owned(), span.style.fg));
        parts.collect::<Vec<_>>()
    };
    let workflow = palette.style(Role::Workflow).fg;
    assert_eq!(
        named("Fix Tests workflow"),
        [
            ("Fix Tests".to_owned(), workflow),
            (" workflow".to_owned(), prose.fg)
        ]
    );
    assert_eq!(named("Fix T…"), [("Fix T…".to_owned(), workflow)]);
    assert_eq!(named("Else"), [("Else".to_owned(), prose.fg)]);
}

/// A line is drawn in the middle of its cell, so a filled edge would stand out of the box.
#[test]
fn the_fill_of_a_selected_row_stays_inside_its_edges() {
    let palette = Palette::new(Theme::dark(), true, false);
    let fill = palette.style(Role::Selected).bg;
    assert!(fill.is_some());
    let area = Rect::new(0, 0, 12, 3);

    let mut from_row = Buffer::empty(area);
    let drawn = row(12, vec![Span::raw("Deny")], Vec::new(), true, &palette);
    from_row.set_line(0, 1, &drawn, 12);
    let mut from_select = Buffer::empty(area);
    let drawn = row(12, vec![Span::raw("Deny")], Vec::new(), false, &palette);
    from_select.set_line(0, 1, &drawn, 12);
    select(&mut from_select, area, 0..1, &palette);

    for buffer in [from_row, from_select] {
        let filled: Vec<bool> = (0..12).map(|x| Some(buffer[(x, 1)].bg) == fill).collect();
        let inside: Vec<bool> = (0..12).map(|x| (1..11).contains(&x)).collect();
        assert_eq!(filled, inside);
        assert_eq!(Some(buffer[(0, 1)].fg), palette.style(Role::Prose).fg);
    }
}
